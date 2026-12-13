// error: directive
#define
int main(void) { return 0; }
// ---
// error: directive
#define 123 456
int main(void) { return 0; }
// ---
// error: directive
#undef
int main(void) { return 0; }
// ---
// error: directive
#include
int main(void) { return 0; }
// ---
// error: boom
#error boom
int main(void) { return 0; }
// ---
// error: directive
#bogus
int main(void) { return 0; }
