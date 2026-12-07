// An in-page confirmation, for anything that can't be undone. ConfirmDialog shows it.

export interface ConfirmRequest {
  title: string;
  body: string;
  items?: string[]; // names to list, such as what's about to be deleted
  action: string; // the confirm button's label
  resolve: (ok: boolean) => void;
}

class Confirmer {
  request = $state<ConfirmRequest | null>(null);

  ask(r: Omit<ConfirmRequest, "resolve">): Promise<boolean> {
    this.request?.resolve(false);
    return new Promise((resolve) => {
      this.request = { ...r, resolve };
    });
  }

  answer(ok: boolean) {
    const r = this.request;
    this.request = null;
    r?.resolve(ok);
  }
}

export const confirmer = new Confirmer();
