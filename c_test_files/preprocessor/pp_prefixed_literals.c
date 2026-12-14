/* Preprocessor handling of encoding-prefixed literals:
   - `#if` evaluation and signedness of L'...', u'...', U'...', and C23 u8'...'
   - stringification (#x) of prefixed string and character literals
   - token pasting (##) of prefixes with string and character literals
   - avoid-paste spacing when a prefix identifier precedes a literal */
#include <stddef.h>
#include <string.h>
#include <uchar.h>

#if L'a' != 97 || L'é' != 0xE9 || L'😀' != 0x1F600
#error "wide char value in #if"
#endif

#if !(L'\xffffffff' < 0) || !(L'a' - 100 < 0)
#error "wide char signedness in #if"
#endif

#if u'a' != 97 || u'é' != 0xE9 || u'\xffff' != 0xFFFF
#error "char16_t value in #if"
#endif

#if (u'\xffff' < 0) || (u'a' - 100 < 0)
#error "char16_t must be unsigned in #if"
#endif

#if U'a' != 97 || U'😀' != 0x1F600 || U'\xffffffff' != 0xFFFFFFFFU
#error "char32_t value in #if"
#endif

#if (U'\xffffffff' < 0) || (U'a' - 100 < 0)
#error "char32_t must be unsigned in #if"
#endif

#if __STDC_VERSION__ >= 202311L
#if u8'a' != 97 || u8'\xff' != 255 || (u8'\xff' < 0) || (u8'a' - 100 < 0)
#error "char8_t value/signedness in #if"
#endif
#endif

#define STR(x) #x
#define PASTE(a, b) a ## b
#define EMPTY

int main(void) {
    /* Stringification preserves prefix and escapes quotes/backslashes */
    if (strcmp(STR(L"a\nb"), "L\"a\\nb\"") != 0) return 1;
    if (strcmp(STR(u"a\"b"), "u\"a\\\"b\"") != 0) return 2;
    if (strcmp(STR(U"x"), "U\"x\"") != 0) return 3;
    if (strcmp(STR(u8"x"), "u8\"x\"") != 0) return 4;
    if (strcmp(STR(L'\n'), "L'\\n'") != 0) return 5;

    /* Token pasting produces valid prefixed literals */
    const wchar_t *pw = PASTE(L, "hi");
    const char16_t *pu16 = PASTE(u, "hi");
    const char32_t *pu32 = PASTE(U, "hi");
    unsigned char cu8[] = PASTE(u8, "hi");
    if (pw[0] != L'h' || pw[1] != L'i' || pw[2] != 0) return 6;
    if (pu16[0] != u'h' || pu16[1] != u'i' || pu16[2] != 0) return 7;
    if (pu32[0] != U'h' || pu32[1] != U'i' || pu32[2] != 0) return 8;
    if (cu8[0] != 'h' || cu8[1] != 'i' || cu8[2] != 0) return 9;

    if (PASTE(L, 'x') != L'x' || PASTE(u, 'x') != u'x' || PASTE(U, 'x') != U'x') return 10;

#if __STDC_VERSION__ >= 202311L
    if (PASTE(u8, 'x') != u8'x') return 11;
#endif

    /* Avoid-paste in -E: `L EMPTY "x"` is two separate tokens, not `L"x"` */
    const char *s = STR(L EMPTY "x");
    if (strcmp(s, "L EMPTY \"x\"") != 0) return 12;

    return 0;
}
