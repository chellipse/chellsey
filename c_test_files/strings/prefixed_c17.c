// std: c17
/* C17-specific prefixed literal behaviour and <wchar.h>/<uchar.h> usage:
   - u8"..." has element type `char` (not `unsigned char`) in C17
   - u8'a' is not a character constant in C17 (it is identifier `u8` + `'a'`)
   - <wchar.h> and <uchar.h> APIs work with wide/UTF-16/UTF-32 literals */
#include <stddef.h>
#include <uchar.h>
#include <wchar.h>

#define u8 10 +

int main(void) {
    /* In C17, u8'a' lexes as identifier `u8` followed by `'a'` */
    if (u8'a' != 10 + 'a') return 1;

#undef u8

    /* In C17, u8"..." has type `char[N]`, decaying to `char *` */
    if (_Generic(u8"abc", char *: 1, unsigned char *: 2, default: 0) != 1) return 2;
    if (_Generic("a" u8"b", char *: 1, unsigned char *: 2, default: 0) != 1) return 3;
    const char *p = u8"hello";
    if (p[0] != 'h' || p[4] != 'o' || p[5] != 0) return 4;

    /* <wchar.h> functions with L"..." literals */
    const wchar_t *ws = L"hello, world";
    if (wcslen(ws) != 12) return 5;
    if (wcscmp(ws, L"hello, " "world") != 0) return 6;
    const wchar_t *found = wcschr(ws, L'w');
    if (!found || wcscmp(found, L"world") != 0) return 7;

    wchar_t copy[16];
    wmemcpy(copy, ws, 13);
    if (wcscmp(copy, ws) != 0) return 8;

    /* <uchar.h> types with u"..." and U"..." literals */
    char16_t u16[] = u"AB";
    char32_t u32[] = U"CD";
    mbstate_t st = { 0 };
    char buf[8];
    size_t n = c16rtomb(buf, u16[0], &st);
    if (n != 1 || buf[0] != 'A') return 9;
    n = c32rtomb(buf, u32[1], &st);
    if (n != 1 || buf[0] != 'D') return 10;

    return 0;
}
