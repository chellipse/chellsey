// Called `inline` definitions here also carry an external definition
// (a prior non-`inline` declaration, or `extern`): an inline-only
// definition provides no definition for a call to link against
// (6.7.4p7). That case is covered by tests/elf_object.rs and, across
// translation units, by tests/driver.rs.
int add1(int x);
inline int add1(int x) { return x + 1; }

int add2(int x);
__inline int add2(int x) { return x + 2; }

int add3(int x);
__inline__ int add3(int x) { return x + 3; }

inline int twice(int x);
inline int twice(int x) { return 2 * x; }
int twice(int x);

int countdown(int n);
inline int countdown(int n) { return n <= 0 ? 0 : countdown(n - 1) + 1; }

extern inline int plus100(int x) { return x + 100; }

// Attributes and typedef names coexist with `inline` in the specifier run.
int five(void);
[[nodiscard]] inline int five(void) { return 5; }

int six(void);
__attribute__((noinline)) inline int six(void) { return 6; }

typedef int Score;
int seven(void);
inline Score seven(void) { return 7; }

typedef int Getter(void);
inline Getter eight;
int eight(void) { return 8; }

inline int unused_path(int x) { return x * 7; }

int main(void) {
    int ok = add1(1) == 2 && add2(1) == 3 && add3(1) == 4 && twice(4) == 8 &&
             plus100(1) == 101 && countdown(5) == 5 && five() == 5 && six() == 6 &&
             seven() == 7 && eight() == 8;
    return ok ? 0 : 1;
}
