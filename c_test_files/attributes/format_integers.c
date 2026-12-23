// std: gnu17
#include <stdio.h>

int main(void) {
    signed char a, n;
    unsigned char b;
    short c, end;
    unsigned short d;
    if (sscanf("-1 2 -3 4", "%hhd %hhu %hd %hu", &a, &b, &c, &d) != 4) return 1;
    printf("%hhd %hhu%hhn %hd %hu%hn\n", a, b, &n, c, d, &end);
    return n != 4 || end != 9;
}
