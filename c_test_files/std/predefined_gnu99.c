// std: gnu99
// Mode-dependent preprocessing, one file per mode: `__STDC_VERSION__`,
// `__STRICT_ANSI__` (ISO modes only), `true` in `#if` (C23 only), and
// `#elifdef` (C23 and GNU modes; strict pre-C23 modes skip it as unknown).
#define A
#if 0
#elifdef A
#define ELIFDEF 1
#else
#define ELIFDEF 0
#endif
#if true
#define TRUE 1
#else
#define TRUE 0
#endif
#ifdef __STRICT_ANSI__
#define STRICT 1
#else
#define STRICT 0
#endif
int main(void) { return __STDC_VERSION__ / 100 % 100 + 32 * STRICT + 64 * TRUE + 128 * ELIFDEF; }
