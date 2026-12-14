/* `static inline` functions have internal linkage (N3220 6.2.2p3), so the
   external-definition rule for inline functions (6.7.4p7) never applies:
   each is an ordinary translation-unit-local function (an STB_LOCAL
   symbol), whether called directly, recursively, after a plain `static`
   redeclaration, or spelled `inline static`. */
static inline int square(int x) { return x * x; }

static inline int fact(int n) { return n <= 1 ? 1 : n * fact(n - 1); }

static inline int later(int x);
static int later(int x);
static inline int later(int x) { return x - 1; }

inline static int spelled_after(void) { return 3; }

static inline void bump(int *p) { *p += 2; }

int main(void) {
    int v = 0;
    bump(&v);
    /* 16 + 24 + 9 + 3 + 2 = 54 */
    return square(4) + fact(4) + later(10) + spelled_after() + v;
}
