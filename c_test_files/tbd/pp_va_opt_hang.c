// error: __VA_OPT__
#define F(...) __VA_OPT__
int main(void) { return 0; }
// ---
// error: __VA_OPT__
#define F(...) __VA_OPT__(1
int main(void) { return 0; }
