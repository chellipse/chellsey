// Stringification preserves the original spelling of a universal
// character name (N3220 6.10.5.3p1): S(\u00e9) -> "\u00e9", and
// T(XS(\u00e9)) -> "\"\\u00e9\"", which names the companion file in
// this directory (its name is exactly those 11 characters), so this
// returns 65. Identifiers still compare by the decoded character.
#define S(x) #x
#define XS(x) S(x)
#define T(x) S(x)
int main(void) {
    int x = 0;
#include T(XS(\u00e9))
    return x;
}
