/* Unselected `_Generic` associations are not evaluated and must not force
   lvalue conversion or array decay on incomplete types or `register` arrays. */
#include <stdio.h>

enum E;
extern enum E x;
extern _Atomic enum E ax;
extern enum E *ep;
struct S;
extern struct S sx;

int g_val = 42;
int n1 = _Generic(0, int: 1, default: x);
int n2 = _Generic(0, int: 2, default: ax);
int n3 = _Generic(0, int: 3, default: sx);
int n4 = _Generic(0, int: 4, default: *ep);
int n5 = _Generic(0, int: 5, default: _Generic(0, int: x, default: 9));
int n6 = _Generic(x, enum E: 6, default: 0);
int *p1 = &_Generic(0, int: g_val, default: x);
enum E *p2 = &x;

enum E { E_VAL = 13 };
enum E x = E_VAL;
_Atomic enum E ax = E_VAL;
enum E *ep = &x;
struct S { int v; };
struct S sx = { 7 };

int main(void) {
    register int arr[2] = { 10, 20 };
    int r1 = _Generic(0, int: 7, default: arr);
    int r2 = _Generic(0, int: 8, default: x);
    printf("%d %d %d %d %d %d %d %d %d %d\n",
           n1, n2, n3, n4, n5, n6, *p1, (int)*p2, r1, r2);
    return 0;
}
