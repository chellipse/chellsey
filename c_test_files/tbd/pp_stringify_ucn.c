// Stringification loses the original spelling of a universal character
// name (N3220 6.10.5.3p1: the string literal shall preserve the spelling
// of each preprocessing token).
// gcc -std=c23 -E:  S(\u00e9)            -> "\u00e9"
//                   T(XS(\u00e9))        -> "\"\\u00e9\""
// and the computed #include below opens the file in this directory whose
// name is exactly those 11 characters, so gcc returns 65.
// chellsey decodes the UCN to the character U+00E9 while lexing, so its
// stringified literal contains the UTF-8 bytes for e-acute instead:
// it looks for a file named "<e-acute>" (with quotes) and fails with
// 'cannot include "\u00e9"' (e-acute shown).
// Token dump observed: gcc token "\u00e9"; chellsey StrLit bytes
// [195, 169] (UTF-8 for U+00E9) with no backslash/u spelling.
#define S(x) #x
#define XS(x) S(x)
#define T(x) S(x)
int main(void) {
    int x = 0;
#include T(XS(\u00e9))
    return x;
}
