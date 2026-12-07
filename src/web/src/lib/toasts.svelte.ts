// Short messages at the bottom of the screen: what a change did, or why it didn't.

export interface Toast {
  id: number;
  text: string;
  error: boolean;
}

class Toasts {
  items = $state<Toast[]>([]);
  #next = 0;

  show(text: string, error = false) {
    const id = this.#next++;
    this.items.push({ id, text, error });
    setTimeout(() => this.dismiss(id), error ? 8000 : 3500);
  }

  error(text: string) {
    this.show(text, true);
  }

  dismiss(id: number) {
    this.items = this.items.filter((t) => t.id !== id);
  }
}

export const toasts = new Toasts();
