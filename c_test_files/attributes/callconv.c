// std: gnu17
#include <stdio.h>

/* 32-bit calling-convention attributes are meaningless on x86-64
   SysV: gcc accepts and ignores them (a -Wattributes warning), and
   `sysv_abi` names the native convention outright. */

__attribute__((stdcall)) static int sc(int x) {
    return x + 1;
}

__attribute__((fastcall)) static int fc(int x) {
    return x + 2;
}

__attribute__((thiscall)) static int tc(int x) {
    return x + 3;
}

__attribute__((sysv_abi)) static int sv(int x) {
    return x + 4;
}

int main(void) {
    int (__attribute__((stdcall)) *p)(int) = sc;
    printf("%d %d %d %d %d\n", sc(10), fc(10), tc(10), sv(10), p(10));
    return 0;
}
