// error: concatenation of string literals
int main(void) { const void *p = L"a" u"b"; return p != 0; }
// ---
// error: concatenation of string literals
int main(void) { const void *p = u"a" U"b"; return p != 0; }
// ---
// error: concatenation of string literals
int main(void) { const void *p = u8"a" L"b"; return p != 0; }
// ---
// error: concatenation of string literals
int main(void) { const void *p = u8"a" u"b"; return p != 0; }
// ---
// error: concatenation of string literals
int main(void) { const void *p = u8"a" U"b"; return p != 0; }
// ---
// error: hex escape out of range
int main(void) { const void *p = "\x100"; return p != 0; }
// ---
// error: hex escape out of range
int main(void) { const void *p = u8"\x100"; return p != 0; }
// ---
// error: hex escape out of range
int main(void) { const void *p = u"\x10000"; return p != 0; }
// ---
// error: hex escape out of range
int main(void) { const void *p = L"\x100000000"; return p != 0; }
// ---
// error: hex escape out of range
int main(void) { const void *p = U"\x100000000"; return p != 0; }
// ---
// error: octal escape out of range
int main(void) { const void *p = u8"\400"; return p != 0; }
// ---
// error: hex escape out of range
int main(void) { return u'\x10000'; }
// ---
// error: hex escape out of range
int main(void) { return L'\x100000000'; }
// ---
// error: hex escape out of range
int main(void) { return (int)U'\x100000000'; }
// ---
// error: hex escape out of range
// std: c23
int main(void) { return u8'\x100'; }
// ---
// error: invalid universal character name
int main(void) { const void *p = L"\ud800"; return p != 0; }
// ---
// error: invalid universal character name
int main(void) { const void *p = U"\U00110000"; return p != 0; }
// ---
// error: invalid universal character name
// std: c17
int main(void) { const void *p = L"\u0041"; return p != 0; }
// ---
// error: unhandled preprocessing token
int main(void) { return L''; }
// ---
// error: unhandled preprocessing token
int main(void) { return u''; }
// ---
// error: unhandled preprocessing token
int main(void) { return (int)U''; }
// ---
// error: unhandled preprocessing token
// std: c23
int main(void) { return u8''; }
// ---
// error: character not encodable in a single UTF-8 code unit
// std: c23
int main(void) { return u8'é'; }
// ---
// error: multi-character literal cannot have an encoding prefix
// std: c23
int main(void) { return u8'ab'; }
// ---
// error: pasting `u8` and `'a'` does not give a valid preprocessing token
// std: c17
#define P(a, b) a ## b
int main(void) { return P(u8, 'a'); }
// ---
// error: cannot initialize array of `char` from a string literal
char a[] = L"ab";
int main(void) { return a[0]; }
// ---
// error: cannot initialize array of `char` from a string literal
char a[] = u"ab";
int main(void) { return a[0]; }
// ---
// error: cannot initialize array of `char` from a string literal
char a[] = U"ab";
int main(void) { return a[0]; }
// ---
// error: cannot initialize array of `int` from a string literal
int a[] = u8"ab";
int main(void) { return a[0]; }
// ---
// error: cannot initialize array of `int` from a string literal
int a[] = u"ab";
int main(void) { return a[0]; }
// ---
// error: cannot initialize array of `int` from a string literal
int a[] = U"ab";
int main(void) { return a[0]; }
// ---
// error: cannot initialize array of `unsigned int` from a string literal
unsigned int a[] = L"ab";
int main(void) { return (int)a[0]; }
// ---
// error: cannot initialize array of `unsigned short` from a string literal
unsigned short a[] = L"ab";
int main(void) { return a[0]; }
// ---
// error: cannot initialize array of `short` from a string literal
short a[] = u"ab";
int main(void) { return a[0]; }
// ---
// error: cannot initialize array of `char` from a string literal
int main(void) { char a[] = L"ab"; return a[0]; }
// ---
// error: initializer-string for array of `int` is too long
int a[2] = L"abc";
int main(void) { return a[0]; }
// ---
// error: initializer-string for array of `unsigned short` is too long
unsigned short a[2] = u"abc";
int main(void) { return a[0]; }
// ---
// error: initializer-string for array of `unsigned int` is too long
unsigned int a[2] = U"abc";
int main(void) { return (int)a[0]; }
// ---
// error: initializer-string for array of `char` is too long
char a[2] = u8"abc";
int main(void) { return a[0]; }
// ---
// error: incompatible types
int main(void) { char a[4] = { L"ab" }; return a[0]; }
// ---
// error: incompatible types
// std: c23
int main(void) { char *p = u8"ab"; return p[0]; }
// ---
// error: incompatible types
int main(void) { char *p = L"ab"; return p[0]; }
// ---
// error: incompatible types
int main(void) { int *p = u"ab"; return p[0]; }
// ---
// error: cannot initialize array of `enum E` from a string literal
enum E { A = 1 };
enum E a[] = L"ab";
int main(void) { return a[0]; }
