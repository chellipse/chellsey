// error: initializer-string for array of `char` is too long
char s[2] = "abc";
int main(void) { return s[0]; }
// ---
// error: cannot initialize array of `int` from a string literal
int s[] = "abc";
int main(void) { return s[0]; }
// ---
// error: array type `char[4]` is not assignable
int main(void) { "abc" = 0; return 0; }
// ---
// error: incompatible types assigning `char *` to `int *`
int *p = "abc";
int main(void) { return 0; }
// ---
// error: initializer-string for array of `char` is too long
int main(void) { char s[2] = "abc"; return s[0]; }
// ---
// error: initializer-string for array of `char` is too long
int main(void) { struct { char s[2]; int n; } v = {"abc", 1}; return v.n; }
// ---
// error: invalid initializer: an array needs a braced list
int main(void) { int s[3] = "ab"; return s[0]; }
// ---
// tbd: encoding-prefixed
int main(void) { return sizeof u8"x"; }
