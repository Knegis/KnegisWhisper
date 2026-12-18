/** Replies share a scope only when they would replace the same data. */
export class ReadScope {
  #revision = 0;
  next(): () => boolean {
    const mine = ++this.#revision;
    return () => mine === this.#revision;
  }
  invalidate(): void {
    this.#revision++;
  }
}
