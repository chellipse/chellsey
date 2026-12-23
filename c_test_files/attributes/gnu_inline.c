int inc(int);
extern __inline__ __attribute__((__gnu_inline__, __always_inline__))
int inc(int x) { return x + 1; }

inline __attribute__((gnu_inline)) int twice(int x) { return x * 2; }

extern inline __attribute__((gnu_inline)) int answer(void) { return 1; }
int answer(void) { return 42; }

int main(void)
{
    int (*volatile fn)(int) = twice;
    return inc(3) != 4 || fn(6) != 12 || answer() != 42;
}
