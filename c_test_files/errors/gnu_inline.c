// error: inconsistent `gnu_inline` attribute
extern inline int f(void);
extern inline __attribute__((gnu_inline)) int f(void) { return 1; }
// ---
// error: inconsistent `gnu_inline` attribute
inline int f(void) __attribute__((gnu_inline));
inline int f(void) { return 1; }
// ---
// error: redefinition of `f`
extern inline __attribute__((gnu_inline)) int f(void) { return 1; }
extern inline __attribute__((gnu_inline)) int f(void) { return 2; }
// ---
// error: redefinition of `f`
inline __attribute__((gnu_inline)) int f(void) { return 1; }
int f(void) { return 2; }
