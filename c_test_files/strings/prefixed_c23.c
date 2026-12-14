// std: c23
/* C23-specific prefixed literal behaviour:
   - u8"..." has element type `char8_t` (`unsigned char`)
   - u8'a' is a UTF-8 character constant of type `char8_t` (`unsigned char`)
   - UCNs < 0xA0 (N2836) are permitted inside string and character literals */
#include <stddef.h>
#include <uchar.h>
#include <wchar.h>

int main(void) {
    /* u8"..." and mixed "a" u8"b" have type `unsigned char[N]` (`char8_t`) */
    if (_Generic(u8"abc", unsigned char *: 1, char *: 2, default: 0) != 1) return 1;
    if (_Generic("a" u8"b", unsigned char *: 1, char *: 2, default: 0) != 1) return 2;
    const char8_t *p = u8"é";
    if (p[0] != 0xC3 || p[1] != 0xA9 || p[2] != 0) return 3;

    /* u8'...' character constant of type `unsigned char` (`char8_t`) */
    if (_Generic(u8'a', unsigned char: 1, char: 2, int: 3, default: 0) != 1) return 4;
    if (sizeof(u8'a') != 1) return 5;
    if (u8'a' != 97 || u8'\xff' != 255 || u8'\377' != 255) return 6;
    /* Promotes to int in C runtime expressions */
    if (!(u8'a' - 100 < 0)) return 7;

    /* C23 allows UCNs < 0xA0 inside string and character literals */
    if ("\u0041"[0] != 'A') return 8;
    if (L'\u0041' != L'A' || u'\u0041' != u'A' || U'\u0041' != U'A' || u8'\u0041' != u8'A')
        return 9;
    const char16_t *ctrl = u"\u0000\u001f\u007f";
    if (ctrl[0] != 0 || ctrl[1] != 0x1F || ctrl[2] != 0x7F || ctrl[3] != 0) return 10;

    /* <wchar.h> works in C23 as well */
    if (wcslen(L"c23") != 3) return 11;

    return 0;
}
