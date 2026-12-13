/* #if evaluation: intmax arithmetic, unsigned comparison, both
   `defined` spellings, undefined identifiers reading as 0, character
   constants, short-circuiting past a division by zero, and the
   #elifdef / #elifndef chain. Each passed check adds its bit. */
#define PRESENT 0

int main(void) {
    int r = 0;
#if -1 < 0u
    r += 1;
#else
    r += 2;
#endif
#if defined PRESENT && defined(PRESENT)
    r += 4;
#endif
#if defined(ABSENT)
    r += 8;
#endif
#if UNDEFINED_NAME == 0
    r += 16;
#endif
#if 'A' == 65 && '\n' == 10 && '\x42' == 66
    r += 32;
#endif
#if 0 && 1 / 0
    r += 64;
#endif
#if 1 || 1 / 0
    r += 128;
#endif
#if 0
    r += 255;
#elifdef PRESENT
    r += 256;
#elifndef ABSENT
    r += 512;
#else
    r += 1024;
#endif
    return (r & 255) + ((r >> 8) & 255);
}
