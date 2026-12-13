/* Integer constants with `wb`/`uwb` suffixes evaluate as `intmax_t`/`uintmax_t`
   in `#if` and `#embed limit(...)` expressions (N3220 6.4.4.1, 6.10.2p6). */
#if 1wb + 2uwb != 3
#error basic wb sum failed
#endif
#if !(-1wb < 0) || !(-1uwb > 0)
#error wb signedness failed
#endif
#if 0x1Fwb != 31 || 0b101uwb != 5 || 010WB != 8 || 1wbu != 1 || 1UWB != 1
#error wb radix or suffix order failed
#endif
#if 0xFFFFFFFFFFFFFFFFwb != -1 || 18446744073709551615uwb != -1uwb
#error wb max value failed
#endif
int main(void) {
    int x =
#embed "byte.bin" limit(1wb)
    ;
    return x;
}
