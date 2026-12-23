// std: gnu17
#include <stdio.h>

/* GNU's obsolete designated-initializer form `{a: 1}` (a pedantic
   warning in gcc) for a single member name. */

struct Inner {
    int x;
    int y;
};

struct Outer {
    struct Inner in;
    int arr[3];
    int z;
};

int main(void) {
    struct Outer o1 = {in: {1, 2}, z: 9};
    struct Outer o2 = {z: 7, in: {3, 4}};
    printf("%d %d %d %d %d %d\n", o1.in.x, o1.in.y, o1.z, o2.in.x, o2.in.y, o2.z);
    return 0;
}
