// error: negative embed gnu::offset
// std: c23
#if __has_embed("missing.bin" gnu::offset(-1))
#endif
// ---
// error: duplicate embed parameter
// std: c23
#if __has_embed("missing.bin" gnu::offset(0) __gnu__::__offset__(1))
#endif
// ---
// error: embed gnu::offset argument is too large
// std: c23
#if __has_embed("missing.bin" gnu::offset(9223372036854775808ULL))
#endif
