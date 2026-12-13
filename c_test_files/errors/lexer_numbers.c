// error: invalid
int main(void) { return 0xee+1; }
// ---
// error: digit separator
int main(void) { return 0'x1; }
// ---
// error: digit separator
int main(void) { return 0x'1; }
// ---
// error: digit separator
int main(void) { return 0'b1; }
// ---
// error: digit separator
int main(void) { return 0b'1; }
// ---
// error: digit separator
int main(void) { return 1'u; }
// ---
// error: digit separator
int main(void) { return 1'LL; }
