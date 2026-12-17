// std: c17
#include <limits.h>
#include <stdio.h>

enum Pos { P0 = 0, P1 = 5 };
enum Neg { N0 = INT_MIN, N1 = 1 };

extern enum Pos g_pos;
unsigned int g_pos = 5;

extern enum Neg g_neg;
int g_neg = -3;

int take_pos(enum Pos x);
int take_pos(unsigned int x) {
    return (int)x + 1;
}

int take_neg(enum Neg x);
int take_neg(int x) {
    return x < 0 ? 1 : 0;
}

int main(void) {
    enum Pos p = P1;
    unsigned int u = 7;
    unsigned int *up = &p;
    enum Pos *pp = &u;
    const unsigned int *cup = &p;
    const enum Pos *cpp = &u;

    enum Neg n = N0;
    int i = -10;
    int *ip = &n;
    enum Neg *np = &i;

    int cond_neg = (*(1 ? &n : &i) < 0);
    int cond_pos = (*(1 ? &p : &u) == 5U);

    int g1 = _Generic(&p, unsigned int *: 1, default: 0);
    int g2 = _Generic(&n, int *: 1, default: 0);
    int g3 = _Generic(1 ? &n : &i, int *: 1, default: 0);
    int g4 = _Generic(1 ? &n : &i, enum Neg *: 1, default: 0);
    int g5 = _Generic(1 ? &p : &u, unsigned int *: 1, default: 0);

    printf("%u %u %u %u | %d %d | %d %d | %d %d %d %d | %d %d %d %d %d\n",
           *up, (unsigned)*pp, *cup, (unsigned)*cpp,
           *ip == INT_MIN, (int)*np,
           cond_neg, cond_pos,
           take_pos(P1), take_neg(N0), (int)g_pos, (int)g_neg,
           g1, g2, g3, g4, g5);
    return 0;
}
