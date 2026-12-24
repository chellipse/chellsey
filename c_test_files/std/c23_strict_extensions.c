// flags: -std=c23
// Strict C23 still accepts what gcc -std=c23 accepts with only a
// warning (or a -pedantic one): old-style definitions, `{}` completing
// an unknown bound at zero, `alignof(expression)`, and a type name as
// the `_Generic` controlling operand.
#include <stdio.h>

static int add(a, b)
  int a;
  int b;
{
  return a + b;
}

int zero[] = {};

int main(void) {
  int local[] = {};
  long l = 0;
  int pick = _Generic(const int, int: 1, const int: 2, default: 0);
  printf("%d %zu %zu %zu %d\n", add(2, 3), sizeof zero, sizeof local, alignof(l), pick);
  return 0;
}
