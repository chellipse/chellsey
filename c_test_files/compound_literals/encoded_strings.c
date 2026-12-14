/* Encoding-prefixed string literals initialize character arrays of the
   matching element type in a compound literal, terminator included. */
#include <stddef.h>
#include <uchar.h>

int main(void) {
    int fails = 0;

    wchar_t *w = (wchar_t[]){L"abc"};
    if (w[0] != L'a' || w[2] != L'c' || w[3] != 0) fails += 1;
    if (sizeof (wchar_t[]){L"abc"} != 4 * sizeof(wchar_t)) fails += 2;

    char16_t *u = (char16_t[]){u"x"};
    if (u[0] != u'x' || u[1] != 0) fails += 4;
    if (sizeof (char16_t[]){u"xy"} != 3 * sizeof(char16_t)) fails += 8;

    char32_t *big = (char32_t[]){U"q"};
    if (big[0] != U'q' || big[1] != 0) fails += 16;

    char *s8 = (char[]){u8"z"};
    if (s8[0] != 'z' || s8[1] != 0) fails += 32;

    const wchar_t *cw = (const wchar_t[]){L"hi"};
    if (cw[1] != L'i') fails += 64;

    return fails == 0 ? 0 : 1;
}
