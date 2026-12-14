/* Encoding-prefixed character constants (C17/C23 6.4.4.4): L'...' (wchar_t =
   int), u'...' (char16_t = unsigned short), U'...' (char32_t = unsigned int). */
#include <stddef.h>
#include <uchar.h>

static int switch_wide(wchar_t c) {
    switch (c) {
    case L'a': return 1;
    case L'é': return 2;
    case L'😀': return 3;
    case L'\xffffffff': return 4;
    default: return 0;
    }
}

int main(void) {
    if (_Generic(L'a', int: 1, default: 0) != 1) return 1;
    if (_Generic(u'a', unsigned short: 1, default: 0) != 1) return 2;
    if (_Generic(U'a', unsigned int: 1, default: 0) != 1) return 3;
    if (sizeof(L'a') != sizeof(wchar_t)) return 4;
    if (sizeof(u'a') != sizeof(char16_t)) return 5;
    if (sizeof(U'a') != sizeof(char32_t)) return 6;

    /* Values: ASCII, UTF-8 source, UCNs, octal, hex */
    if (L'a' != 97 || L'é' != 0xE9 || L'中' != 0x4E2D || L'😀' != 0x1F600) return 7;
    if (L'\777' != 0x1FF || L'\xffffffff' != -1 || L'\x0000000041' != 'A') return 8;
    if (L'\u00e9' != 0xE9 || L'\U0001f600' != 0x1F600 || L'\u0024' != '$') return 9;

    if (u'a' != 97 || u'é' != 0xE9 || u'中' != 0x4E2D) return 10;
    if (u'\777' != 0x1FF || u'\xd800' != 0xD800 || u'\xffff' != 0xFFFF) return 11;
    if (u'\u00e9' != 0xE9 || u'\u0040' != '@') return 12;

    if (U'a' != 97U || U'é' != 0xE9U || U'😀' != 0x1F600U) return 13;
    if (U'\777' != 0x1FFU || U'\xffffffff' != 0xFFFFFFFFU || U'\U0001f600' != 0x1F600U) return 14;

    /* Promotions in runtime C expressions:
       u'a' (unsigned short) promotes to int; U'a' (unsigned int) stays unsigned. */
    if (!(u'a' - 100 < 0)) return 15;
    if (!(U'a' - 100 > 0)) return 16;
    if (!(L'a' - 100 < 0)) return 17;

    if (switch_wide(L'a') != 1 || switch_wide(L'é') != 2
        || switch_wide(L'😀') != 3 || switch_wide(L'\xffffffff') != 4)
        return 18;

    return 0;
}
