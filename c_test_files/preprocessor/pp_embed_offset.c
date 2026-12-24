// flags: -std=c23

#define SKIP (2 - 1)
#if __has_embed("byte.bin" gnu::offset(SKIP) limit(1)) != __STDC_EMBED_FOUND__
#error offset within resource
#endif
#if __has_embed("byte.bin" __gnu__::__offset__(2)) != __STDC_EMBED_EMPTY__
#error offset at end of resource
#endif
#if __has_embed("byte.bin" gnu::offset(9223372036854775807ULL)) != __STDC_EMBED_EMPTY__
#error offset past end of resource
#endif
#if __has_embed("byte.bin" gnu::offset(1) limit(0)) != __STDC_EMBED_EMPTY__
#error zero limit after skipping
#endif
#if __has_embed("missing.bin" gnu::offset(1)) != __STDC_EMBED_NOT_FOUND__
#error missing resource with offset
#endif

static const unsigned char bytes[] = {
#embed "byte.bin" __gnu__::__offset__(SKIP) limit(1) prefix(7,) suffix(,8)
};
static const unsigned char empty[] = {
#embed "byte.bin" limit(1) gnu::offset(3) prefix(9,) suffix(,9) if_empty(6)
};

int main(void) {
    return sizeof bytes != 3 || bytes[0] != 7 || bytes[1] != 99 || bytes[2] != 8
        || sizeof empty != 1 || empty[0] != 6;
}
