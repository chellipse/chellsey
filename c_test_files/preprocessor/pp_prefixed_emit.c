/* Token-for-token -E test for encoding-prefixed literals (no system headers
   so pp_diff.py compares the full preprocessed output against gcc). */
#define STR(x) #x
#define PASTE(a, b) a ## b
#define EMPTY

#if L'a' == 97 && u'a' == 97 && U'a' == 97 && L'\xffffffff' < 0 && u'\xffff' > 0 && U'\xffffffff' > 0
static const int *w = PASTE(L, "hello");
static const unsigned short *u16 = PASTE(u, "hi");
static const unsigned int *u32 = PASTE(U, "yo");
static const char *s1 = STR(L"a\nb");
static const char *s2 = STR(u"a\"b");
static const char *s3 = STR(L'\n');
static const char *s4 = STR(L EMPTY "x");
#endif

int main(void) {
    return (w[0] - L'h') + (u16[0] - u'h') + (int)(u32[0] - U'y')
         + (s1[0] - 'L') + (s2[0] - 'u') + (s3[0] - 'L') + (s4[0] - 'L');
}
