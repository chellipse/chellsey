// error: redefined
#define X 1
#define X 2
int main(void) { return X; }
// ---
// error: defined
#define defined 1
int main(void) { return 0; }
// ---
// error: extra tokens
#define A 1
#undef A int main(void) { return 0; }
