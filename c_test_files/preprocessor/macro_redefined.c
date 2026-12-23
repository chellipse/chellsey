/* Redefining a macro with a different definition is a warning in gcc
   ("X" redefined; an error only under -pedantic-errors), and the later
   definition wins. Identical redefinitions are silent, including the
   same tokens with the same spacing, but a spacing-only difference
   (the S_ISX case) counts as a different definition. */
#include <stdio.h>

#define X 1
#define X 2
static const int vx = X;
#undef X

#define Y 1+2
#define Y 1 + 2
static const int vy = Y;
#undef Y

#define Z 1
#define Z() 9
static const int vz = Z();
#undef Z

#define F(a) (a)
#define F(b) ((b)+1)
static const int vf = F(10);
#undef F

#define G(a) (a)
#define G(a, ...) ((a)+1)
static const int vg = G(10, 99);
#undef G

#define S_ISX(m) ((m) & 1)
#define S_ISX(m)  ((m)&1)
static const int vs = S_ISX(3);
#undef S_ISX

#define SAME 42
#define SAME 42
static const int vsame = SAME;

int main(void) {
    printf("%d %d %d %d %d %d %d\n", vx, vy, vz, vf, vg, vs, vsame);
    return !(vx == 2 && vy == 3 && vz == 9 && vf == 11 && vg == 11 && vs == 1 &&
             vsame == 42);
}
