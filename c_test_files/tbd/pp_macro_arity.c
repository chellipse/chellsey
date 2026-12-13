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
