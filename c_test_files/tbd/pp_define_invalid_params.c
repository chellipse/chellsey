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
