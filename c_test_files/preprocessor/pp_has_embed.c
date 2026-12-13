/* N3220 6.10.2: `__has_embed` evaluates to `__STDC_EMBED_NOT_FOUND__` (0),
   `__STDC_EMBED_FOUND__` (1), or `__STDC_EMBED_EMPTY__` (2), sharing resource
   lookup and parameter parsing with `#embed`, and tests as defined under
   `defined`/`#ifdef`. */

#if !defined(__has_embed)
#error __has_embed must be defined
#endif
#ifndef __has_embed
#error __has_embed must satisfy #ifdef
#endif

#define RES "byte.bin"
#define A_NULL </dev/null>
#define ZERO_LIM limit(0)
#define HAS_EMB(x) __has_embed(x)

int main(void) {
    int ok = 0;

#if __has_embed("pp_has_embed.c") == __STDC_EMBED_FOUND__
    ok += 1;
#endif
#if __has_embed("byte.bin") == 1 && __has_embed(RES) == 1 && HAS_EMB("byte.bin") == 1
    ok += 2;
#endif
#if __has_embed("/dev/null") == __STDC_EMBED_EMPTY__ && __has_embed(</dev/null>) == 2 && __has_embed(A_NULL) == 2
    ok += 4;
#endif
#if __has_embed("byte.bin" limit(0)) == __STDC_EMBED_EMPTY__ && __has_embed("byte.bin" ZERO_LIM) == 2
    ok += 8;
#endif
#if __has_embed("byte.bin" __limit__(1) prefix(1,) suffix(,2) if_empty(0)) == __STDC_EMBED_FOUND__
    ok += 16;
#endif
#if __has_embed("no_such_resource_xyz.bin") == __STDC_EMBED_NOT_FOUND__ && __has_embed("nested") == 0
    ok += 32;
#endif
#if __has_embed("byte.bin" bogus(1)) == __STDC_EMBED_NOT_FOUND__ && __has_embed("byte.bin" vendor::opt(1 + )) == 0
    ok += 64;
#endif
#if 0
    ok += 128;
#elif __has_embed("byte.bin") == __STDC_EMBED_FOUND__
    ok += 128;
#endif

    return ok == 255 ? 0 : 1;
}
