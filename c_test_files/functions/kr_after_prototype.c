// std: gnu17
#include <stdio.h>

/* A K&R definition that follows a prototype composes with it: the
   composite type is the prototype, so parameters arrive as the
   prototype's types (float), not promoted (double) — calls on both
   sides of the definition must agree with gcc. */

void func(float a);
void func2(float a);

void func2(a)
float a;
{
    printf("%g\n", a);
}

int main(void) {
    func(1);
    func2(1);
    func(2.5);
    func2(2.5);
    return 0;
}

void func(a)
float a;
{
    printf("%g\n", a);
}
