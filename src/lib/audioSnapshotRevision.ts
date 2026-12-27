/** Full snapshots are ordered by capture, never by arrival or request time.
 * An equal revision is a duplicate of one capture, not a new scalar update.
 * Local optimistic updates do not consume revisions.
 */
export class AudioSnapshotRevisionGate {
  private highest: bigint | null = null;
  accept(value: unknown): boolean {
    if (value == null) return this.highest === null;
    if (typeof value !== "string" || !/^(0|[1-9]\d{0,19})$/.test(value)) return false;
    const revision = BigInt(value);
    if (revision > 18446744073709551615n || (this.highest !== null && revision <= this.highest)) return false;
    this.highest = revision;
    return true;
  }
}
