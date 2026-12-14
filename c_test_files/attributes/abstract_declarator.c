/* GNU attributes inside a cast's abstract declarator, before the `*`:
   `(int (__attribute__((noinline)) *)(void))fp`. */
#define ATTR __attribute__((__noinline__))

int f(void) { return 42; }
int g(int x) { return x + 1; }

int main(void) {
    int (*fp)(void) = &f;
    int b = ((int(ATTR *)(void))fp)();
    if (b - 42) return 1;

    int (*gp)(int) = &g;
    int c = ((int(__attribute__((unused)) *)(int))gp)(41);
    if (c - 42) return 2;

    /* the same placement in a named declarator */
    int (__attribute__((unused)) *hp)(int) = &g;
    if (hp(1) - 2) return 3;

    if (sizeof(int(ATTR *)(void)) != sizeof(int (*)(void))) return 4;
    return 0;
}
