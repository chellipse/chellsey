// std: gnu17
#include <stdio.h>

/* `optimize` retunes one function's optimisation flags. It never
   changes semantics, only performance — and this compiler has no
   autovectorizer for `no-tree-vectorize` to disable — so accepting
   and ignoring it is correct (zstd annotates its decompress loops
   with exactly this). */

__attribute__((optimize("no-tree-vectorize"))) static int sum(int n) {
    int s = 0;
    for (int i = 1; i <= n; i++)
        s += i;
    return s;
}

__attribute__((optimize("O2"))) static int twice(int x) {
    return x * 2;
}

int main(void) {
    printf("%d %d\n", sum(100), twice(21));
    return 0;
}
