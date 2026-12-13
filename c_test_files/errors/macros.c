// error: __VA_OPT__
#define F(...) __VA_OPT__
int main(void) { return 0; }
// ---
// error: __VA_OPT__
#define F(...) __VA_OPT__(1
int main(void) { return 0; }
// ---
// error: __VA_OPT__
#define F(...) __VA_OPT__ 1
int main(void) { return 0; }
// ---
// error: parameter
#define F(a,
int main(void) { return 0; }
// ---
// error: parameter
#define F(a
int main(void) { return 0; }
// ---
// error: parameter
#define F(
int main(void) { return 0; }
// ---
// error: parameter
#define F(1) 2
int main(void) { return 0; }
// ---
// error: parameter
#define F(a, a) (a)
int main(void) { return F(1, 2); }
// ---
// error: parameter
#define F(a,) (a)
int main(void) { return F(1, 2); }
// ---
// error: parameter
#define F(..., a) (a)
int main(void) { return 0; }
// ---
// error: __VA_ARGS__
#define F(a) __VA_ARGS__
int main(void) { return F(1); }
// ---
// error: __VA_OPT__
#define F(a) __VA_OPT__(1)
int main(void) { return F(1); }
// ---
// error: arguments
#define F(a) (a)
int main(void) { return F(1, 2); }
// ---
// error: arguments
#define F() 1
int main(void) { return F(2); }
// ---
// error: arguments
#define F(a, b) (a)
int main(void) { return F(1); }
// ---
// error: arguments
#define F(a, b) ((a) + (b))
int main(void) { return F(1); }
// ---
// error: arguments
#define F(a, b, ...) (a)
int main(void) { return F(1); }
// ---
// error: redefined
#define X 1
#define X 2
int main(void) { return X; }
// ---
// error: redefined
#define X 1+2
#define X 1 + 2
int main(void) { return X; }
// ---
// error: redefined
#define X 1
#define X() 1
int main(void) { return 0; }
// ---
// error: redefined
#define F(a) (a)
#define F(b) (b)
int main(void) { return F(1); }
// ---
// error: redefined
#define F(a) (a)
#define F(a, ...) (a)
int main(void) { return F(1); }
// ---
// error: defined
#define defined 1
int main(void) { return 0; }
// ---
// error: defined
#undef defined
int main(void) { return 0; }
// ---
// error: extra tokens
#define A 1
#undef A int main(void) { return 0; }
// ---
// error: macro name
#define
int main(void) { return 0; }
// ---
// error: macro name
#define 123 1
int main(void) { return 0; }
// ---
// error: whitespace
#define FOO+1
int main(void) { return 0; }
// ---
// error: __VA_ARGS__
#define __VA_ARGS__ 1
int main(void) { return 0; }
// ---
// error: __VA_OPT__
#define __VA_OPT__ 1
int main(void) { return 0; }
// ---
// error: __VA_ARGS__
#define O __VA_ARGS__
int main(void) { return 0; }
// ---
// error: __VA_OPT__
#define O __VA_OPT__(1)
int main(void) { return 0; }
// ---
// error: __VA_OPT__
#define F(...) __VA_OPT__(__VA_OPT__(1))
int main(void) { return 0; }
// ---
// error: `#` must be followed by a macro parameter
#define F(a) #
int main(void) { return 0; }
// ---
// error: `#` must be followed by a macro parameter
#define F(a) #b
int main(void) { return 0; }
// ---
// error: `#` must be followed by a macro parameter
#define F(a) #1
int main(void) { return 0; }
// ---
// error: `#` must be followed by a macro parameter
#define F(...) __VA_OPT__(#1)
int main(void) { return 0; }
// ---
// error: `##` cannot appear at either end
#define O ## a
int main(void) { return 0; }
// ---
// error: `##` cannot appear at either end
#define O a ##
int main(void) { return 0; }
// ---
// error: `##` cannot appear at either end
#define F(a) ## a
int main(void) { return 0; }
// ---
// error: `##` cannot appear at either end
#define F(a) a ##
int main(void) { return 0; }
// ---
// error: `##` cannot appear at either end
#define F(...) __VA_OPT__(## a)
int main(void) { return 0; }
// ---
// error: `##` cannot appear at either end
#define F(...) __VA_OPT__(a ##)
int main(void) { return 0; }
// ---
// error: does not give a valid preprocessing token
#define CAT(a, b) a ## b
int main(void) { return CAT(+, -); }
// ---
// error: does not give a valid preprocessing token
#define CAT(a, b) a ## b
int main(void) { return CAT(/, /); }
// ---
// error: pasting `"a + b"` and `"'c'"` does not give a valid preprocessing token
#define BAD(a, b) #a ## #b
int main(void) { return BAD(a   +   b, 'c'); }
// ---
// error: pasting `"a + 1, 2"` and `"1, 2"` does not give a valid preprocessing token
#define BAD_OPT(...) #__VA_OPT__(a + __VA_ARGS__) ## #__VA_ARGS__
int main(void) { return BAD_OPT(1, 2); }
// ---
// error: unterminated
#define F(x) ((x) + 1)
#define OPEN F(
#define ID(x) x
int main(void) { return ID(OPEN 41)); }
// ---
// error: unterminated
#define F(x) ((x) + 1)
#define G(x) F(x
#define ID(x) x
int main(void) { return ID(G(1))); }
// ---
// error: unterminated
#define F(x) ((x) + 1)
#if F(1
int main(void) { return 0; }
#endif
// ---
// error: unterminated
#define F(x) ((x) + 1)
int main(void) { return F(1
// ---
// error: unterminated
#define F(x) ((x) + 1)
int main(void) { return F(
