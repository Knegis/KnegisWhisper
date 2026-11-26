#!/usr/bin/env node
/**
 * Measures a sidecar pin, rather than copying one from a release note.
 *
 * `config/sidecars.json` has said "run tools/sidecar-pin rather than editing by
 * hand" since the first sidecar was added. This is that tool. It did not exist,
 * which meant the one instruction protecting the digests was unfollowable — and
 * a digest nobody can reproduce is a digest nobody can check.
 *
 * What it does, per target:
 *
 *   1. Downloads the asset to a temporary file, hashing as it streams. Nothing
 *      is held in memory; a CUDA build of llama.cpp is 260 MB.
 *   2. Records the **observed** size, not the size the release page reports.
 *   3. Reads the archive's index and finds the executable, so
 *      `executableInArchive` is measured too. That path is guessed more often
 *      than the digest is, and a wrong one fails at first launch with an error
 *      about a missing file rather than about a wrong pin.
 *   4. Measures what the asset extracts to -- the sum of the entries inside the
 *      payload directory, which is what `install::extract_with_limit` actually
 *      writes, not the archive's whole uncompressed size. `maxExtractedSizeBytes`
 *      is that figure plus headroom; see `withHeadroom` for why the ceiling is a
 *      judgement while everything around it is a measurement.
 *   5. Prints a JSON fragment ready to paste, or writes it with `--write`.
 *
 * Archives are read with a central-directory reader for zip and a header walk
 * for tar.gz, tar.xz and tar.bz2, rather than with a dependency. This tool
 * runs in the contracts job, which has no `npm install`.
 *
 * Two shapes need no archive reader at all:
 *   - `--bare`: the release asset has no archive around it -- yt-dlp ships a
 *     bare executable on every platform. There is no index to read; the
 *     digest of the download already covers the whole executable.
 *   - tar.xz (ffmpeg on Linux) and tar.bz2 (sherpa-onnx, almost everywhere):
 *     Node's `zlib` has no XZ or bzip2 decoder the way it has one for gzip,
 *     so reading their entries shells out to the system `xz` or `bzip2`
 *     binary (both present on every CI image this project targets, and
 *     bundled with Git for Windows) rather than hand-rolling an LZMA2 or
 *     bzip2 decoder for a tool that never ships inside the application. The
 *     Rust installer, which does ship, uses `lzma-rs` and `bzip2-rs` instead
 *     -- see `crates/sidecar/src/install.rs`.
 *
 * Usage:
 *   node tools/sidecar-pin/pin.mjs \
 *     --repo ggml-org/llama.cpp --release b9763 \
 *     --asset llama-b9763-bin-win-cpu-x64.zip \
 *     --target windows-x86_64 --executable llama-server
 *
 *   node tools/sidecar-pin/pin.mjs \
 *     --repo yt-dlp/yt-dlp --release 2024.08.06 \
 *     --asset yt-dlp.exe --bare \
 *     --target windows-x86_64 --executable yt-dlp.exe
 *
 *   node tools/sidecar-pin/pin.mjs --verify        # re-measure every pinned target
 *
 *   node tools/sidecar-pin/pin.mjs --extracted            # report extracted sizes
 *   node tools/sidecar-pin/pin.mjs --extracted --write    # and set the ceilings
 *
 * `--verify` is the reason this is worth having beyond the first pin: it proves
 * the bytes at a URL still hash to what is committed. A release retagged in
 * place is otherwise invisible. It also re-measures the extracted size and
 * fails if a committed ceiling has become too tight to install through, which
 * is the failure mode that would otherwise reach a user as "the download
 * refused itself".
 */

import { spawn } from "node:child_process";
import { download as downloadArtifact, PinMismatch } from "../model-pin/pin.mjs";
import { createReadStream, readFileSync, writeFileSync } from "node:fs";
import { open } from "node:fs/promises";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { pipeline } from "node:stream/promises";
import { Writable } from "node:stream";
import { createGunzip, createInflateRaw } from "node:zlib";

import { describe } from "../model-pin/retry.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const MANIFEST = join(REPO_ROOT, "config/sidecars.json");

function die(message) {
  throw new Error(message);
}

/** Parse `--flag value` pairs and bare `--flag` switches. */
function args(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 1) {
    const token = argv[i];
    if (!token.startsWith("--")) continue;
    const name = token.slice(2);
    const next = argv[i + 1];
    if (next === undefined || next.startsWith("--")) {
      out[name] = true;
    } else {
      out[name] = next;
      i += 1;
    }
  }
  return out;
}

/* ----------------------------------------------------------------- download */

/**
 * Download `url`, streaming to disk, and return its digest and observed size.
 *
 * Redirects are followed explicitly and counted. GitHub's release download
 * endpoint always redirects to object storage, so refusing redirects outright
 * would make this tool unable to do its job — but a redirect chain that does not
 * terminate is how a download ends up somewhere unintended, so it is bounded.
 *
 * A dropped connection is retried twice, from byte 0 and from `url` rather
 * than the URL a redirect led to (KNEG-413, `tools/model-pin/retry.mjs`). On
 * 2026-10-05 one socket GitHub closed ended the weekly check at its 19th of 21
 * targets. Anything else throws, having removed the partial file. `options`
 * replaces the retry's delays and sleep, for tests.
 */
export function download(url, label, options = {}) {
  return downloadArtifact(url, label, null, options);
}

/* ------------------------------------------------------------ archive index */

/**
 * Entry names in a zip, from its central directory.
 *
 * Read from the end of the file rather than by decompressing anything, so a
 * 400 MB archive costs a few kilobytes of reads.
 */
const MAX_ZIP_DIRECTORY = 16 * 1024 * 1024;
const MAX_ARCHIVE_OUTPUT = 2 * 1024 * 1024 * 1024;
const MAX_ENTRY_OUTPUT = 1024 * 1024 * 1024;

function consumeChunks(consume) {
  return new Writable({
    write(chunk, _encoding, done) {
      try {
        consume(chunk);
        done();
      } catch (error) {
        done(error);
      }
    },
  });
}

async function readBlock(handle, offset, length) {
  const bytes = Buffer.alloc(length);
  let done = 0;
  while (done < length) {
    const read = await handle.read(bytes, done, length - done, offset + done);
    if (!read.bytesRead) throw new Error("truncated archive");
    done += read.bytesRead;
  }
  return bytes;
}

export async function zipEntries(path, maxOutput = MAX_ARCHIVE_OUTPUT) {
  const handle = await open(path, "r");
  try {
    const { size } = await handle.stat();
    // The end-of-central-directory record is within the last 64 KiB + 22 bytes,
    // because the comment field it may carry is capped at 64 KiB.
    const tailLength = Math.min(size, 65_557);
    const tail = await readBlock(handle, size - tailLength, tailLength);

    let eocd = -1;
    for (let i = tail.length - 22; i >= 0; i -= 1) {
      if (tail.readUInt32LE(i) === 0x0605_4b50) {
        eocd = i;
        break;
      }
    }
    if (eocd === -1) return null;

    const count = tail.readUInt16LE(eocd + 10);
    const directoryStart = tail.readUInt32LE(eocd + 16);
    const directorySize = tail.readUInt32LE(eocd + 12);

    // Zip64: the 32-bit fields saturate and the real values live in a separate
    // record. Not expected for these archives, but a silent wrong answer here
    // would be a wrong `executableInArchive`.
    if (directoryStart === 0xffff_ffff || count === 0xffff) {
      return null;
    }

    const directoryEnd = size - tailLength + eocd;
    if (directorySize > MAX_ZIP_DIRECTORY || directoryStart > directoryEnd ||
        directorySize > directoryEnd - directoryStart || count * 46 > directorySize) {
      throw new Error("invalid or oversized ZIP central directory");
    }
    const directory = await readBlock(handle, directoryStart, directorySize);

    const entries = [];
    let offset = 0;
    while (offset < directory.length && entries.length < count) {
      if (directory.length - offset < 46 || directory.readUInt32LE(offset) !== 0x0201_4b50) throw new Error("invalid ZIP central header");
      const nameLength = directory.readUInt16LE(offset + 28);
      const extraLength = directory.readUInt16LE(offset + 30);
      const commentLength = directory.readUInt16LE(offset + 32);
      const next = offset + 46 + nameLength + extraLength + commentLength;
      if (next > directory.length) throw new Error("truncated ZIP central entry");
      entries.push({
        name: directory.toString("utf8", offset + 46, offset + 46 + nameLength),
        method: directory.readUInt16LE(offset + 10),
        compressedSize: directory.readUInt32LE(offset + 20),
        localOffset: directory.readUInt32LE(offset + 42),
      });
      offset = next;
    }

    if (entries.length !== count) throw new Error("incomplete ZIP central directory");
    let remaining = maxOutput;
    for (const entry of entries) {
      entry.size = await inflatedLength(handle, entry, directoryStart, Math.min(MAX_ENTRY_OUTPUT, remaining));
      remaining -= entry.size;
      if (entry.name.endsWith("/") && entry.size !== 0) throw new Error("nonempty ZIP directory");
    }
    return entries;
  } finally {
    await handle.close();
  }
}

/**
 * How many bytes a zip entry actually produces, by decompressing it.
 *
 * **Not** `uncompressed_size` from the central directory, which is a
 * *declaration*, not a measurement. The `zip` crate the Rust installer reads
 * these archives with bounds an entry's reader by the *compressed* size
 * (zip-2.4.2/src/read.rs, `make_reader`), not by that field, so a zip can
 * declare one byte and hand over a megabyte -- and
 * `crates/sidecar/src/install.rs` therefore refuses on the bytes that arrive.
 * A ceiling measured off the declaration would be measured against a number
 * the installer does not use.
 */
async function inflatedLength(handle, entry, end, limit) {
  if (entry.localOffset + 30 > end) throw new Error("invalid local ZIP header offset");
  const header = await readBlock(handle, entry.localOffset, 30);
  if (header.readUInt32LE(0) !== 0x0403_4b50 || header.readUInt16LE(8) !== entry.method) {
    throw new Error("invalid local ZIP header");
  }
  const start = entry.localOffset + 30 + header.readUInt16LE(26) + header.readUInt16LE(28);
  if (start > end || entry.compressedSize > end - start) throw new Error("truncated ZIP payload");
  if (entry.method === 0) {
    if (entry.compressedSize > limit) throw new Error("ZIP output exceeds the pinning limit");
    return entry.compressedSize;
  }
  if (entry.method !== 8) throw new Error("unsupported ZIP compression method");
  if (entry.compressedSize === 0) return 0;

  let count = 0;
  const compressed = handle.createReadStream({ start, end: start + entry.compressedSize - 1, autoClose: false });
  await pipeline(compressed, createInflateRaw(), consumeChunks((chunk) => {
    if (chunk.length > limit - count) throw new Error("ZIP output exceeds the pinning limit");
    count += chunk.length;
  }));
  return count;
}

/** Accumulate entry metadata while skipping payload bytes as they arrive. */
export class TarIndex {
  constructor(limit = MAX_ARCHIVE_OUTPUT) {
    this.remaining = limit;
    this.header = Buffer.alloc(512);
    this.headerBytes = 0;
    this.skip = 0;
    this.headers = 0;
    this.ended = false;
    this.entries = [];
  }

  write(chunk) {
    if (chunk.length > this.remaining) throw new Error("tar output exceeds the pinning limit");
    this.remaining -= chunk.length;
    let offset = 0;
    while (offset < chunk.length && !this.ended) {
      if (this.skip) {
        const consumed = Math.min(chunk.length - offset, this.skip);
        this.skip -= consumed;
        offset += consumed;
        continue;
      }
      const copied = chunk.copy(this.header, this.headerBytes, offset, offset + 512 - this.headerBytes);
      this.headerBytes += copied;
      offset += copied;
      if (this.headerBytes !== 512) continue;
      this.headerBytes = 0;
      if (this.header.every((byte) => byte === 0)) {
        this.ended = true;
        continue;
      }
      if (++this.headers > 100_000) throw new Error("tar archive has too many entries");
      const name = this.header.toString("utf8", 0, 100).replace(/\0.*$/, "");
      const field = this.header.toString("latin1", 124, 136);
      if (!name || !/^ *[0-7]+[\0 ]*$/.test(field)) throw new Error("invalid tar entry size or name");
      const size = Number.parseInt(field, 8);
      if (size > MAX_ENTRY_OUTPUT) throw new Error("tar entry exceeds the pinning limit");
      const type = this.header.toString("latin1", 156, 157);
      if (!["x", "g", "L", "K"].includes(type)) {
        this.entries.push({ name, size: type === "0" || type === "\0" ? size : 0 });
      }
      this.skip = Math.ceil(size / 512) * 512;
    }
  }

  finish() {
    if (this.headerBytes) throw new Error("truncated tar header");
    if (this.skip) throw new Error("truncated tar entry");
    return this.entries;
  }
}



/**
 * The archive-internal directory whose contents get installed. Mirrors
 * `Asset::payload_dir` in `crates/sidecar/src/manifest.rs`.
 */
function payloadDirOf(executableInArchive) {
  const index = Math.max(
    executableInArchive.lastIndexOf("/"),
    executableInArchive.lastIndexOf("\\")
  );
  return index === -1 ? "" : executableInArchive.slice(0, index);
}

/**
 * How many bytes `install::extract_with_limit` would write for this asset.
 *
 * Mirrors `install::payload_relative`: names are normalised to forward slashes,
 * the payload directory prefix is stripped, and anything outside it is skipped.
 * That last part is why this is not simply "the archive's uncompressed size" --
 * the Windows whisper archive carries `main.exe`, `SDL2.dll`, `llama.dll` and a
 * dozen test binaries that are never written, and counting them would inflate
 * the ceiling into meaninglessness.
 */
function extractedBytes(entries, payloadDir) {
  let total = 0;
  for (const { name, size } of entries) {
    const normalised = name.replace(/\\/g, "/");
    let relative = normalised;
    if (payloadDir !== "") {
      const prefix = `${payloadDir.replace(/\\/g, "/")}/`;
      if (!normalised.startsWith(prefix)) continue;
      relative = normalised.slice(prefix.length);
    }
    if (relative === "" || relative.endsWith("/")) continue;
    total += size;
  }
  return total;
}

/** Entry names in a tar.gz, by gunzipping (Node's `zlib` does this natively)
 * and walking 512-byte headers. */
export async function tarGzEntries(path, limit = MAX_ARCHIVE_OUTPUT) {
  const index = new TarIndex(limit);
  await pipeline(createReadStream(path), createGunzip(), consumeChunks((chunk) => index.write(chunk)));
  return index.finish();
}

/** Use the system codecs for xz and bzip2. Only one stream chunk and the
 * bounded tar header index are retained in the parent process. */
export async function tarCommandEntries(path, command, limit = MAX_ARCHIVE_OUTPUT) {
  const index = new TarIndex(limit);
  const child = spawn(command, ["--decompress", "--stdout", "--keep", path], {
    stdio: ["ignore", "pipe", "ignore"],
    windowsHide: true,
  });
  const exited = new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("close", (code) => {
      if (code === 0) resolve();
      else reject(new Error(command + " could not decompress the archive (exit " + code + ")"));
    });
  });
  const parsed = pipeline(child.stdout, consumeChunks((chunk) => index.write(chunk))).catch((error) => {
    child.kill();
    throw error;
  });
  const [output, processExit] = await Promise.allSettled([parsed, exited]);
  if (output.status === "rejected") throw output.reason;
  if (processExit.status === "rejected") throw processExit.reason;
  return index.finish();
}

/**
 * Find the one entry that is the executable we asked for.
 *
 * Ambiguity is an error, not a first match. `llama-server` and
 * `llama-server.exe` in one archive would be a real question about which to run,
 * and picking silently is how the wrong one gets pinned.
 */
function findExecutable(entries, executable) {
  const wanted = [executable, `${executable}.exe`];
  const matches = entries
    .map((e) => e.name)
    .filter((name) => wanted.includes(name.split("/").pop()));

  if (matches.length === 0) {
    die(
      `no entry named ${wanted.join(" or ")} in the archive. It contains:\n  ` +
        entries
          .slice(0, 40)
          .map((e) => e.name)
          .join("\n  ")
    );
  }
  if (matches.length > 1) {
    die(`the archive has ${matches.length} candidates and no way to choose: ${matches.join(", ")}`);
  }
  return matches[0];
}

/**
 * `zip`, `tar-gz`, `tar-xz` or `tar-bz2`, from the asset name.
 *
 * Never guesses `bare`: an asset with no recognised archive extension is far
 * more likely a typo than a bare executable, so that shape is only ever
 * chosen by the explicit `--bare` flag, not inferred here.
 */
function archiveKind(asset) {
  if (asset.endsWith(".zip")) return "zip";
  if (asset.endsWith(".tar.gz") || asset.endsWith(".tgz")) return "tar-gz";
  if (asset.endsWith(".tar.xz") || asset.endsWith(".txz")) return "tar-xz";
  if (asset.endsWith(".tar.bz2") || asset.endsWith(".tbz2")) return "tar-bz2";
  return die(
    `${asset} is neither a .zip, .tar.gz, .tar.xz nor .tar.bz2, so its index cannot be read. If ` +
      "it ships with no archive at all, pass --bare."
  );
}

async function entriesOf(path, kind) {
  const entries =
    kind === "zip"
      ? await zipEntries(path)
      : kind === "tar-gz"
        ? await tarGzEntries(path)
        : kind === "tar-xz"
          ? await tarCommandEntries(path, "xz")
          : await tarCommandEntries(path, "bzip2");
  if (entries === null) {
    die("the archive index could not be read (zip64 archives are not supported)");
  }
  return entries;
}

/* ------------------------------------------------------- the output ceiling */

/**
 * A decompression-bomb ceiling, from a measured extracted size.
 *
 * **This is the one judgement in this tool.** Everything else it emits is
 * measured: the digest is hashed from the bytes, the size comes from `stat`,
 * the executable path is read out of the archive's index, and the extracted
 * total is the sum of what `install::extract_with_limit` would actually write.
 * The ceiling is that measurement plus 25%, rounded up to the next MiB.
 *
 * One stated rule applied to every target, rather than 21 numbers chosen one at
 * a time. That makes the headroom reproducible and arguable as a rule instead
 * of as a list.
 *
 * **Why 25%.** The drift a pinned asset sees between one upstream build and the
 * next is a few percent -- a rebuilt binary, an added microarchitecture DLL, a
 * change in debug symbols -- not a multiple. 25% absorbs that without leaving
 * the ceiling meaningless: something that decompresses to several times what
 * was measured is still refused. Being wrong high costs protection; being wrong
 * low refuses a legitimate install, so it errs high -- the same reasoning
 * `SHERPA_PINS` in `tools/integration-audit/generate-provider-registry.mjs`
 * gives for its two hand-chosen ceilings (663 MB measured, 750 MiB pinned).
 *
 * The headroom is not a substitute for re-pinning. An upstream change large
 * enough to matter changes the digest, and `--verify` fails on that first.
 */
const HEADROOM = 1.25;
const MIB = 1024 * 1024;

function withHeadroom(measured) {
  return Math.ceil((measured * HEADROOM) / MIB) * MIB;
}

/**
 * What one target extracts to, measured off the bytes the manifest pins.
 *
 * Refuses to measure an asset whose digest has moved: a ceiling derived from
 * bytes that are not the pinned bytes pins the wrong number, and quietly.
 */
async function measureExtracted(name, target, spec) {
  const measured = await download(spec.url, `${name}-${target}`, { expectedSize: spec.sizeBytes });
  try {
    if (measured.sha256 !== spec.sha256) {
      die(
        `${name}/${target}: committed digest ${spec.sha256}, measured ${measured.sha256}. ` +
          "Re-pin the asset before measuring what it extracts to."
      );
    }

    // `Bare` is copied verbatim by `install::extract_bare`, so its extracted
    // size is its download size -- and there is no header that could claim
    // otherwise, which makes it the one kind whose ceiling cannot be lied to.
    if (spec.archive === "bare") {
      return { extracted: measured.sizeBytes, ceiling: measured.sizeBytes };
    }

    const entries = await entriesOf(measured.path, spec.archive);
    const extracted = extractedBytes(entries, payloadDirOf(spec.executableInArchive));
    return { extracted, ceiling: withHeadroom(extracted) };
  } finally {
    await measured.cleanup();
  }
}

/**
 * Measure every published target's extracted size and report it against the
 * committed ceiling. With `--write`, set the ceiling from the measurement.
 *
 * Separate from `--verify` because it is what runs *before* a ceiling exists;
 * `--verify` then re-runs the same measurement as a check.
 */
async function extracted(only, write) {
  const manifest = JSON.parse(readFileSync(MANIFEST, "utf8"));
  const rows = [];

  for (const sidecar of manifest.sidecars) {
    if (only && sidecar.name !== only) continue;
    for (const [target, spec] of Object.entries(sidecar.targets)) {
      if (spec.availability !== "published") continue;
      console.error(`${sidecar.name} / ${target}`);

      const { extracted: size, ceiling } = await measureExtracted(sidecar.name, target, spec);
      rows.push({
        target: `${sidecar.name}/${target}`,
        archive: spec.archive,
        download: spec.sizeBytes,
        extracted: size,
        ceiling,
        committed: spec.maxExtractedSizeBytes ?? null,
      });
      if (write) spec.maxExtractedSizeBytes = ceiling;
    }
  }

  const number = (n) => (n === null ? "-" : n.toLocaleString("en-US"));
  const width = (key) => Math.max(...rows.map((r) => number(r[key]).length));
  console.log(
    `\n${"target".padEnd(Math.max(...rows.map((r) => r.target.length)))}  ` +
      `${"archive".padEnd(7)}  ${"download".padStart(width("download"))}  ` +
      `${"extracted".padStart(width("extracted"))}  ${"ceiling".padStart(width("ceiling"))}  ` +
      "committed"
  );
  for (const row of rows) {
    console.log(
      `${row.target.padEnd(Math.max(...rows.map((r) => r.target.length)))}  ` +
        `${row.archive.padEnd(7)}  ${number(row.download).padStart(width("download"))}  ` +
        `${number(row.extracted).padStart(width("extracted"))}  ` +
        `${number(row.ceiling).padStart(width("ceiling"))}  ${number(row.committed)}`
    );
  }
  console.log(
    `\n${rows.length} target(s). "extracted" is measured; "ceiling" is that figure plus ` +
      `${Math.round((HEADROOM - 1) * 100)}% rounded up to the next MiB, which is a judgement.`
  );

  if (write) {
    writeFileSync(MANIFEST, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
    console.error(`\nwrote maxExtractedSizeBytes for ${rows.length} target(s) to ${MANIFEST}`);
  }
}

/* ---------------------------------------------------------------- measuring */

async function measure({ repo, release, asset, executable, bare }) {
  const url = `https://github.com/${repo}/releases/download/${release}/${asset}`;

  console.error(`  downloading ${asset}${bare ? " (bare, no archive)" : ""} …`);
  const measured = await download(url, asset);

  try {
    if (bare) {
      // There is no archive to index, so `--executable` is taken as the
      // on-disk name verbatim rather than searched for. The digest above
      // already covers the whole file -- the strongest row in the table, not
      // a weaker one, since there is no container to have extracted wrong.
      return {
        availability: "published",
        url,
        archive: "bare",
        sha256: measured.sha256,
        sizeBytes: measured.sizeBytes,
        executableInArchive: executable,
        // `Bare` is copied verbatim, so the extracted size *is* the download
        // size. Headroom would be meaningless here: a ceiling above the
        // measured length could only ever be reached by a different file, and
        // the digest already rules that out.
        maxExtractedSizeBytes: measured.sizeBytes,
      };
    }

    const kind = archiveKind(asset);
    const entries = await entriesOf(measured.path, kind);
    const executableInArchive = findExecutable(entries, executable);
    const extracted = extractedBytes(entries, payloadDirOf(executableInArchive));

    return {
      availability: "published",
      url,
      archive: kind,
      sha256: measured.sha256,
      sizeBytes: measured.sizeBytes,
      executableInArchive,
      // A judgement, not a measurement -- see `withHeadroom`. The measured
      // figure is printed beside it so the headroom is visible.
      maxExtractedSizeBytes: withHeadroom(extracted),
    };
  } finally {
    await measured.cleanup();
  }
}

/* ------------------------------------------------------------------- verify */

/**
 * Re-measure every published target in the manifest and report disagreements.
 *
 * This is what makes a pin more than a comment: a release retagged in place
 * changes the bytes and nothing else, and only re-hashing notices.
 *
 * A target that cannot be downloaded, after `download`'s retries, is reported
 * and the run goes on to the rest; the exit is still non-zero (KNEG-413).
 */
async function verify(only) {
  const manifest = JSON.parse(readFileSync(MANIFEST, "utf8"));
  let checked = 0;
  const wrong = [];
  const unreachable = [];

  for (const sidecar of manifest.sidecars) {
    if (only && sidecar.name !== only) continue;
    for (const [target, spec] of Object.entries(sidecar.targets)) {
      if (spec.availability !== "published") continue;
      console.error(`${sidecar.name} / ${target}`);

      let measured;
      try {
        measured = await download(spec.url, `${sidecar.name}-${target}`, { expectedSize: spec.sizeBytes });
      } catch (error) {
        if (error instanceof PinMismatch) checked += 1;
        (error instanceof PinMismatch ? wrong : unreachable).push(`${sidecar.name}/${target}: ${describe(error)}`);
        continue;
      }
      checked += 1;
      try {
        if (measured.sha256 !== spec.sha256) {
          wrong.push(
            `${sidecar.name}/${target}: committed ${spec.sha256}, measured ${measured.sha256}`
          );
        } else if (measured.sizeBytes !== spec.sizeBytes) {
          wrong.push(
            `${sidecar.name}/${target}: committed ${spec.sizeBytes} bytes, measured ${measured.sizeBytes}`
          );
        } else if (spec.archive === "bare") {
          // No archive index to disagree with the pin: the digest and size
          // checks above already cover the entire file. The ceiling is the
          // download size, so it is checked against the same figure.
          if (spec.maxExtractedSizeBytes < measured.sizeBytes) {
            wrong.push(
              `${sidecar.name}/${target}: maxExtractedSizeBytes is ` +
                `${spec.maxExtractedSizeBytes} but the file it copies verbatim is ` +
                `${measured.sizeBytes} bytes, so no install could ever succeed`
            );
          }
        } else {
          const entries = await entriesOf(measured.path, spec.archive);
          if (!entries.some((e) => e.name === spec.executableInArchive)) {
            wrong.push(
              `${sidecar.name}/${target}: the archive has no ${spec.executableInArchive}`
            );
          }
          // A ceiling below what the asset really extracts to refuses every
          // install of it -- the failure mode `docs/PLATFORM_SUPPORT.md`
          // records for the sherpa `sizeMb` figure, which was the *extracted*
          // footprint used as a download bound. Caught here rather than by a
          // user.
          const size = extractedBytes(entries, payloadDirOf(spec.executableInArchive));
          if (size > spec.maxExtractedSizeBytes) {
            wrong.push(
              `${sidecar.name}/${target}: extracts to ${size} bytes, over its ` +
                `maxExtractedSizeBytes of ${spec.maxExtractedSizeBytes}. Re-run ` +
                "--extracted --write."
            );
          }
        }
      } finally {
        await measured.cleanup();
      }
    }
  }

  if (wrong.length > 0) {
    console.error(`\nsidecar-pin --verify: ${wrong.length} of ${checked} targets disagree`);
    for (const line of wrong) console.error(`  ${line}`);
  }
  if (unreachable.length > 0) {
    console.error(
      `\nsidecar-pin --verify: ${unreachable.length} target(s) could not be downloaded, so they ` +
        "were not checked"
    );
    for (const line of unreachable) console.error(`  ${line}`);
  }
  if (wrong.length > 0 || unreachable.length > 0) process.exit(1);
  console.log(`sidecar-pin --verify: ${checked} target(s) match the committed pins.`);
}

/* --------------------------------------------------------------------- main */

async function main(argv) {
  const options = args(argv);

  if (options.verify) {
    await verify(typeof options.sidecar === "string" ? options.sidecar : null);
    return;
  }
  if (options.extracted) {
    await extracted(
      typeof options.sidecar === "string" ? options.sidecar : null,
      Boolean(options.write)
    );
    return;
  }

  for (const required of ["repo", "release", "asset", "target"]) {
    if (typeof options[required] !== "string") {
      die(`--${required} is required. See the header of this file for an example.`);
    }
  }
  const executable = typeof options.executable === "string" ? options.executable : null;
  if (!executable) die("--executable is required: the path in the archive is measured, not guessed");

  const spec = await measure({
    repo: options.repo,
    release: options.release,
    asset: options.asset,
    executable,
    bare: Boolean(options.bare),
  });

  console.error(`\n${options.target}:`);
  console.log(JSON.stringify({ [options.target]: spec }, null, 2));

  if (options.write) {
    if (typeof options.sidecar !== "string") {
      die("--write needs --sidecar <name> so it knows which entry to update");
    }
    const manifest = JSON.parse(readFileSync(MANIFEST, "utf8"));
    const sidecar = manifest.sidecars.find((s) => s.name === options.sidecar);
    if (!sidecar) die(`no sidecar named ${options.sidecar} in config/sidecars.json`);
    sidecar.targets[options.target] = spec;
    writeFileSync(MANIFEST, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
    console.error(`wrote ${options.sidecar}/${options.target} to config/sidecars.json`);
  }
}

// Only as the entry point, so the tests can import `download` without starting
// a measurement (KNEG-413). The network paths throw rather than exit; this is
// the one place a failure becomes the tool's one-line message and exit 1.
const isMain = isEntryPoint(import.meta.url);
if (isMain) {
  try {
    await main(process.argv.slice(2));
  } catch (error) {
    console.error("sidecar-pin: " + describe(error));
    process.exitCode = 1;
  }
}
