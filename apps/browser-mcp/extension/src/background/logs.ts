export class EventBuffer {
  private values: any[] = [];
  private dropped = 0;
  private sizes: number[] = [];
  private bytes = 0;
  push(value: any) {
    const encoded = JSON.stringify(value);
    if (encoded.length > 64000) value = { truncated: true, preview: encoded.slice(0, 64000) };
    const size = Math.min(encoded.length, 64100);
    while (this.values.length && (this.values.length >= 1000 || this.bytes + size > 2 * 1024 * 1024)) { this.values.shift(); this.bytes -= this.sizes.shift()!; this.dropped++; }
    this.values.push(value); this.sizes.push(size); this.bytes += size;
  }
  clear() { this.values = []; this.sizes = []; this.bytes = 0; this.dropped = 0; }
  read(limit: number) { return { entries: this.values.slice(-limit), dropped: this.dropped, truncated: this.dropped > 0 || this.values.length > limit, capacity: 1000 }; }
}
