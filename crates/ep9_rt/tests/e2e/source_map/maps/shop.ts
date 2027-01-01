export class Shop {
  constructor(readonly name: string) {
    if (!name) throw new TypeError('no name');
  }
  open(guest: string): void {
    	throw new Error(`${this.name}: closed for ${guest}`);
  }
  async wait(guest: string): Promise<void> {
    await null;
    this.open(guest);
  }
}
export function visit(shop: Shop): void {
  shop.open('x');
}
