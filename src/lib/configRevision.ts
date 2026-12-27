/** Orders full runtime snapshots independently of the ducking/meter context.
 * Equal revisions can be an event and its corresponding direct reply. Once a
 * revisioned backend is observed, omitted or malformed revisions fail closed. */
export class ConfigRevisionGate {
  private highest: bigint | null = null;
  accept(value: unknown): boolean {
    if (value == null) return this.highest === null;
    if (typeof value !== "string" || !/^(0|[1-9]\d{0,19})$/.test(value)) return false;
    const revision = BigInt(value);
    if (revision > 18446744073709551615n || (this.highest !== null && revision < this.highest)) return false;
    this.highest = revision;
    return true;
  }
}
