// error: universal character
int main(void) { int \u0041 = 1; return 0; }
// ---
// error: universal character
int main(void) { int \uD800 = 1; return 0; }
// ---
// error: universal character
int main(void) { int \U00110000 = 1; return 0; }
// ---
// error: universal character
int main(void) { int \u00a9 = 1; return 0; }
// ---
// error: not valid in an identifier
// std: c23
int main(void) { int \u0024x = 1; return \u0024x; }
// ---
// error: not valid in an identifier
// std: gnu23
int main(void) { int a\U00000024b = 1; return a\U00000024b; }

