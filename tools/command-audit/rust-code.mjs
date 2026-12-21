// Leave Rust syntax and line numbers intact. In particular 'a and '_ are
// lifetimes, and raw strings may contain quotes, comment markers or Rust.
export function rustCode(source) {
  const tokens = /\/\/[^\n]*|\/\*|(?:b|c)?r(#*)"(?:[\s\S]*?)"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\(?:u\{[^}]+\}|x\w\w|.)|[^'\\\n])'/g;
  let previous = 0, out = "";
  for (let match; (match = tokens.exec(source));) {
    out += source.slice(previous, match.index);
    if (match[0] === "/*") {
      let depth = 1;
      const delimiter = /\/\*|\*\//g;
      delimiter.lastIndex = tokens.lastIndex;
      while (depth) {
        const next = delimiter.exec(source);
        if (!next) throw Error("Unterminated Rust comment");
        depth += next[0] === "/*" ? 1 : -1;
      }
      tokens.lastIndex = delimiter.lastIndex;
    }
    out += source.slice(match.index, tokens.lastIndex).replace(/[^\n]/g, " ");
    previous = tokens.lastIndex;
  }
  return out + source.slice(previous);
}
