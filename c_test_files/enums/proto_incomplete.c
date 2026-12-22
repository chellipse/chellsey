/* Forward-declared enums (including `_Atomic enum`) are valid parameter and
   return types in prototypes and function pointer types; definitions and calls
   are valid once the enum is completed. */
#include <stdio.h>

enum Never;
void never_called(enum Never);
void never_called_atomic(_Atomic enum Never);

enum E;
int take_plain(enum E);
int take_atomic(_Atomic enum E);
enum E make_e(int);
_Atomic enum E make_ae(int);
int (*fp_plain)(enum E);
int (*fp_atomic)(_Atomic enum E);

enum Wide;
unsigned long long take_wide(_Atomic enum Wide);

enum E { E_A = 10, E_B = 25 };
enum Wide { W_BIG = 1ULL << 40 };

int take_plain(enum E e) {
    return (int)e + 1;
}

int take_atomic(_Atomic enum E e) {
    return (int)e + 2;
}

enum E make_e(int n) {
    return n ? E_B : E_A;
}

_Atomic enum E make_ae(int n) {
    return n ? E_B : E_A;
}

unsigned long long take_wide(_Atomic enum Wide w) {
    return (unsigned long long)w + 7ULL;
}

int main(void) {
    fp_plain = take_plain;
    fp_atomic = take_atomic;
    enum E e1 = make_e(0);
    enum E e2 = make_ae(1);
    printf("%d %d %d %d %d %d %llu\n",
           take_plain(e1),
           take_atomic(e2),
           fp_plain(e2),
           fp_atomic(e1),
           (int)e1,
           (int)e2,
           take_wide(W_BIG));
    return 0;
}
