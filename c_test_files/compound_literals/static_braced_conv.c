/* Braced scalar/complex compound literals of a different type inside static
   initializers: GCC evaluates the compound literal in its own type and
   converts the constant value as by assignment. */
#include <complex.h>
#include <stdatomic.h>
#include <stdio.h>

short g_short = {(int){1}};
struct T { short s; } g_t = { (int){2} };
short g_arr[2] = { (int){3}, 4 };
struct B { int x:2; } g_b = {(int){1}};
struct B2 { unsigned short x:4; } g_b2 = {(double){3.9}};
struct W { struct B b; } g_w = {(int){1}};
double g_d = {(int){1.9}};
int g_trunc = {(unsigned short){70000}};
int g_nested = (int){(unsigned short){70000}};
short g_from_atomic = {(_Atomic int){42}};
_Atomic short g_to_atomic = {(int){17}};
_Complex double g_cd = {(_Complex float){2.5f}};
double g_from_c = {(_Complex double){3.5}};
int g_target = 99;
void *g_vp = {(int *){&g_target}};
short *g_sp = &(short){(int){11}};

static short static_local(void) {
    static short s = {(int){5}};
    return s;
}

int main(void) {
    printf("%d %d %d %d %d %d %u %d %.1f %d %d %d %d %.1f %.1f %.1f %d %d\n",
           (int)g_short,
           (int)g_t.s,
           (int)g_arr[0],
           (int)g_arr[1],
           (int)static_local(),
           g_b.x,
           (unsigned)g_b2.x,
           g_w.b.x,
           g_d,
           g_trunc,
           g_nested,
           (int)g_from_atomic,
           (int)atomic_load(&g_to_atomic),
           creal(g_cd),
           cimag(g_cd),
           g_from_c,
           *(int *)g_vp,
           (int)*g_sp);
    return 0;
}
