// Counts changes this app has made to the tree, so views showing it know to load it again.

class Tree {
  version = $state(0);

  changed() {
    this.version++;
  }
}

export const tree = new Tree();
