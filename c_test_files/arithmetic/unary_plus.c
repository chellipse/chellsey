/* Unary `+` accepts any arithmetic operand, performs the integer promotions,
   and yields the promoted value (N3220 6.5.4.3p2). Constant expressions using
   unary `+` remain valid integer constant expressions and null pointer
   constants (6.3.2.3p3, 6.6). */
int main(void) {
    char c = -5;
    unsigned char uc = 250;
    short s = -100;
    unsigned short us = 60000;
    bool b = true;
    int i = -7;
    unsigned int u = 1u;
    long l = -9L;
    unsigned long ul = 1UL;
    if (+c != -5) return 1;
    if (+uc != 250) return 2;
    if (+s != -100) return 3;
    if (+us != 60000) return 4;
    if (+b != 1) return 5;
    if (+i != -7) return 6;
    if ((+u - 2u) <= 0) return 7;
    if (+l != -9L) return 8;
    if ((+ul - 2UL) <= 0) return 9;
    if (+ +c != -5) return 10;
    if (-+c != 5) return 11;
    if (+-c != 5) return 12;
    int *p = +0;
    if (p != 0) return 13;
    int *q = +(char)0;
    if (q != 0) return 14;
    int a[+3];
    a[0] = 42;
    switch (+a[0]) {
        case +42: return 0;
        default: return 15;
    }
}
