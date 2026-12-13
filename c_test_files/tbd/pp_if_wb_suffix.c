/* C23 `wb`/`uwb` integer constants in `#if` evaluate as intmax_t/uintmax_t and
   do not need `_BitInt` type support (N3220 6.4.4.1, 6.10.2p13). gcc accepts
   and returns 1; chellsey rejects the `wb` suffix in `#if`. */
#if 1wb + 2uwb == 3
int main(void) { return 1; }
#else
int main(void) { return 2; }
#endif
