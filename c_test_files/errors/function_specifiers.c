// error: variable `x` declared `inline`
inline int x;
int main(void) { return 0; }
// ---
// error: variable `x` declared `_Noreturn`
_Noreturn int x;
int main(void) { return 0; }
// ---
// error: variable `x` declared `inline`
int main(void) { inline int x = 1; return x; }
// ---
// error: parameter `x` declared `inline`
int f(inline int x) { return x; }
int main(void) { return f(1); }
// ---
// error: parameter `x` declared `_Noreturn`
int f(_Noreturn int x) { return x; }
int main(void) { return f(1); }
// ---
// error: cannot inline function `main`
inline int main(void) { return 0; }
// ---
// error: `main` declared `_Noreturn`
_Noreturn int main(void) { return 0; }
// ---
// error: function specifier in a type name
int main(void) { return (inline int)1; }
// ---
// error: function specifier in a type name
int main(void) { return (_Noreturn int)1; }
// ---
// error: typedef `F` declared `inline`
typedef inline int F(void);
int main(void) { return 0; }
// ---
// error: typedef `F` declared `_Noreturn`
typedef _Noreturn void F(void);
int main(void) { return 0; }
// ---
// error: typedef `F` declared `inline`
int main(void) { typedef inline int F(void); return 0; }
// ---
// error: variable `x` declared `inline`
typedef int T;
inline T x;
int main(void) { return 0; }
