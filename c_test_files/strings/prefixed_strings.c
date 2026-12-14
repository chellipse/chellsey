/* Encoding-prefixed string literals (C17/C23 6.4.5): L"..." (wchar_t/int,
   UTF-32), u"..." (char16_t/unsigned short, UTF-16 with surrogate pairs),
   U"..." (char32_t/unsigned int, UTF-32), and u8"..." (UTF-8), including
   escapes, UCNs, mixed-prefix concatenation, array initialization (static,
   local, braced, struct), alignment, and interning. */
#include <stddef.h>
#include <stdint.h>
#include <uchar.h>

static const wchar_t *g_wide = L"hello";
static const char16_t *g_u16 = u"a😀𝄞";
static const char32_t *g_u32 = U"é中😀";

static wchar_t g_w_arr[] = L"abc";
static wchar_t g_w_exact[3] = L"xyz";
static wchar_t g_w_pad[6] = L"hi";
static const wchar_t g_w_braced[] = { L"ok" };
static wchar_t g_w_empty[] = L"";
static char16_t g_u16_arr[] = u"é😀";
static char16_t g_u16_pad[5] = u"ab";
static char32_t g_u32_arr[] = U"é😀";
static char32_t g_u32_exact[2] = U"pq";
static char g_u8_char[] = u8"é";
static signed char g_u8_schar[] = u8"ab";
static unsigned char g_u8_uchar[] = "a" u8"b";

struct S {
    wchar_t w[4];
    char16_t u[4];
    char32_t U[3];
    char s[4];
};
static struct S g_s = { L"ab", u"cd", U"ef", u8"gh" };

_Static_assert(1, L"wide static_assert message");
_Static_assert(1, u"utf16 static_assert message");
_Static_assert(1, U"utf32 static_assert message");
_Static_assert(1, u8"utf8 static_assert message");

int main(void) {
    /* Types via _Generic and sizeof */
    if (_Generic(L"a", int *: 1, default: 0) != 1) return 1;
    if (_Generic(u"a", unsigned short *: 1, default: 0) != 1) return 2;
    if (_Generic(U"a", unsigned int *: 1, default: 0) != 1) return 3;
    if (_Generic(&L"ab", int (*)[3]: 1, default: 0) != 1) return 4;
    if (_Generic(&u"ab", unsigned short (*)[3]: 1, default: 0) != 1) return 5;
    if (_Generic(&U"ab", unsigned int (*)[3]: 1, default: 0) != 1) return 6;

    if (sizeof L"ab" != 3 * sizeof(wchar_t)) return 7;
    if (sizeof u"ab" != 3 * sizeof(char16_t)) return 8;
    if (sizeof U"ab" != 3 * sizeof(char32_t)) return 9;
    if (sizeof u"😀" != 3 * sizeof(char16_t)) return 10; /* surrogate pair + NUL */
    if (sizeof U"😀" != 2 * sizeof(char32_t)) return 11;
    if (sizeof u8"é" != 3) return 12;
    if (sizeof L"" != sizeof(wchar_t)) return 13;
    if (sizeof u"" != sizeof(char16_t)) return 14;
    if (sizeof U"" != sizeof(char32_t)) return 15;

    /* UTF-8 source decoding + UTF-16 surrogate pairs */
    if (g_wide[0] != L'h' || g_wide[4] != L'o' || g_wide[5] != 0) return 16;
    if (g_u16[0] != 0x0061 || g_u16[1] != 0xD83D || g_u16[2] != 0xDE00
        || g_u16[3] != 0xD834 || g_u16[4] != 0xDD1E || g_u16[5] != 0)
        return 17;
    if (g_u32[0] != 0x00E9 || g_u32[1] != 0x4E2D || g_u32[2] != 0x1F600 || g_u32[3] != 0)
        return 18;

    /* Escapes: simple, octal (\777), wider hex, leading zeros, UCNs */
    const wchar_t *ew = L"\n\t\r\a\b\f\v\'\"\?\\\777\x12345678\xffffffff\x000000000041\u00e9\U0001f600\u0024\u0040\u0060";
    if (ew[0] != '\n' || ew[1] != '\t' || ew[10] != '\\' || ew[11] != 0x1FF) return 19;
    if (ew[12] != 0x12345678 || ew[13] != -1 || ew[14] != 0x41) return 20;
    if (ew[15] != 0x00E9 || ew[16] != 0x1F600 || ew[17] != '$' || ew[18] != '@' || ew[19] != '`')
        return 21;

    const char16_t *eu16 = u"\777\xd800\xffff\x00000041\u00e9\U0001f600";
    if (eu16[0] != 0x01FF || eu16[1] != 0xD800 || eu16[2] != 0xFFFF || eu16[3] != 0x0041
        || eu16[4] != 0x00E9 || eu16[5] != 0xD83D || eu16[6] != 0xDE00 || eu16[7] != 0)
        return 22;

    const char32_t *eu32 = U"\777\x12345678\xffffffff\x00000041\u00e9\U0001f600";
    if (eu32[0] != 0x1FFU || eu32[1] != 0x12345678U || eu32[2] != 0xFFFFFFFFU
        || eu32[3] != 0x41U || eu32[4] != 0xE9U || eu32[5] != 0x1F600U || eu32[6] != 0U)
        return 23;

    /* Mixed-prefix concatenation per C17 6.4.5p5 */
    const wchar_t *cw1 = "a" L"b" "c" L"d";
    const wchar_t *cw2 = "\x1234" L"a";
    const wchar_t *cw3 = "é" L"!";
    const wchar_t *cw4 = L"\x41" "1"; /* escape does not cross token boundary */
    if (cw1[0] != L'a' || cw1[1] != L'b' || cw1[2] != L'c' || cw1[3] != L'd' || cw1[4] != 0)
        return 24;
    if (cw2[0] != 0x1234 || cw2[1] != L'a' || cw2[2] != 0) return 25;
    if (cw3[0] != 0x00E9 || cw3[1] != L'!' || cw3[2] != 0) return 26;
    if (cw4[0] != 0x41 || cw4[1] != L'1' || cw4[2] != 0) return 27;

    const char16_t *cu16 = "😀" u"!" "\x00ff";
    if (cu16[0] != 0xD83D || cu16[1] != 0xDE00 || cu16[2] != u'!' || cu16[3] != 0x00FF
        || cu16[4] != 0)
        return 28;

    const char32_t *cu32 = "€" U"!" "\x12345";
    if (cu32[0] != 0x20ACU || cu32[1] != U'!' || cu32[2] != 0x12345U || cu32[3] != 0U)
        return 29;

    /* Static arrays */
    if (sizeof g_w_arr != 4 * sizeof(wchar_t) || g_w_arr[2] != L'c' || g_w_arr[3] != 0) return 30;
    if (sizeof g_w_exact != 3 * sizeof(wchar_t) || g_w_exact[2] != L'z') return 31;
    if (g_w_pad[0] != L'h' || g_w_pad[1] != L'i' || g_w_pad[2] != 0 || g_w_pad[5] != 0) return 32;
    if (sizeof g_w_braced != 3 * sizeof(wchar_t) || g_w_braced[1] != L'k') return 33;
    if (sizeof g_w_empty != sizeof(wchar_t) || g_w_empty[0] != 0) return 34;
    if (sizeof g_u16_arr != 4 * sizeof(char16_t) || g_u16_arr[0] != 0xE9
        || g_u16_arr[1] != 0xD83D || g_u16_arr[2] != 0xDE00 || g_u16_arr[3] != 0)
        return 35;
    if (g_u16_pad[0] != u'a' || g_u16_pad[1] != u'b' || g_u16_pad[2] != 0 || g_u16_pad[4] != 0)
        return 36;
    if (sizeof g_u32_arr != 3 * sizeof(char32_t) || g_u32_arr[0] != 0xE9U
        || g_u32_arr[1] != 0x1F600U || g_u32_arr[2] != 0U)
        return 37;
    if (sizeof g_u32_exact != 2 * sizeof(char32_t) || g_u32_exact[1] != U'q') return 38;
    if (sizeof g_u8_char != 3 || (unsigned char)g_u8_char[0] != 0xC3
        || (unsigned char)g_u8_char[1] != 0xA9 || g_u8_char[2] != 0)
        return 39;
    if (g_u8_schar[0] != 'a' || g_u8_schar[1] != 'b' || g_u8_schar[2] != 0) return 40;
    if (g_u8_uchar[0] != 'a' || g_u8_uchar[1] != 'b' || g_u8_uchar[2] != 0) return 41;
    if (g_s.w[1] != L'b' || g_s.w[3] != 0 || g_s.u[1] != u'd' || g_s.u[3] != 0
        || g_s.U[1] != U'f' || g_s.U[2] != 0 || g_s.s[1] != 'h' || g_s.s[3] != 0)
        return 42;

    /* Local automatic arrays: unknown bound, exact, padded, braced, 2D, struct */
    wchar_t lw[] = L"abc";
    wchar_t lw_pad[5] = L"x";
    wchar_t lw_braced[] = { L"yz" };
    wchar_t lw_2d[2][4] = { L"one", L"two" };
    char16_t lu16[4] = u"ab";
    char32_t lu32[] = U"é";
    unsigned char lu8[] = u8"é";
    struct S ls = { L"12", u"34", U"56", u8"78" };
    if (sizeof lw != 4 * sizeof(wchar_t) || lw[0] != L'a' || lw[2] != L'c' || lw[3] != 0) return 43;
    if (lw_pad[0] != L'x' || lw_pad[1] != 0 || lw_pad[4] != 0) return 44;
    if (sizeof lw_braced != 3 * sizeof(wchar_t) || lw_braced[0] != L'y' || lw_braced[1] != L'z')
        return 45;
    if (lw_2d[0][2] != L'e' || lw_2d[1][0] != L't' || lw_2d[1][3] != 0) return 46;
    if (lu16[0] != u'a' || lu16[1] != u'b' || lu16[2] != 0 || lu16[3] != 0) return 47;
    if (sizeof lu32 != 2 * sizeof(char32_t) || lu32[0] != 0xE9U || lu32[1] != 0U) return 48;
    if (sizeof lu8 != 3 || lu8[0] != 0xC3 || lu8[1] != 0xA9 || lu8[2] != 0) return 49;
    if (ls.w[0] != L'1' || ls.u[1] != u'4' || ls.U[0] != U'5' || ls.s[1] != '8') return 50;

    /* Alignment & interning */
    if ((uintptr_t)L"aligned" % _Alignof(wchar_t) != 0) return 51;
    if ((uintptr_t)u"aligned" % _Alignof(char16_t) != 0) return 52;
    if ((uintptr_t)U"aligned" % _Alignof(char32_t) != 0) return 53;
    if (L"merged-wide" != L"merged-" "wide") return 54;
    if (u"merged-u16" != "merged-" u"u16") return 55;
    if (U"merged-u32" != U"merged-" "u32") return 56;
    if (&L"Foobar"[2] - &L"Foobar"[0] != 2) return 57;
    if (&u"Foobar"[3] - &u"Foobar"[0] != 3) return 58;
    if (&U"Foobar"[4] - &U"Foobar"[0] != 4) return 59;

    return 0;
}
