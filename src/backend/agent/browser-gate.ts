let read: () => boolean = () => true;

export function configureBrowserGate(reader: () => boolean): void {
  read = reader;
}

export function browserAllowed(): boolean {
  return read();
}
