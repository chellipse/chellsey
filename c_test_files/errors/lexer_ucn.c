// error: universal character
int main(void) { int \u0041 = 1; return 0; }
// ---
// error: universal character
int main(void) { int \u0024 = 1; return 0; }
// ---
// error: universal character
int main(void) { int \uD800 = 1; return 0; }
// ---
// error: universal character
int main(void) { int \U00110000 = 1; return 0; }
// ---
// error: universal character
int main(void) { int \u00a9 = 1; return 0; }
