#include <stdio.h>
static int pick(int x) {
  int r;
  {
    __label__ a, b;
    void *t[] = {&&a, &&b};
    goto *t[x & 1];
  a:
    r = 10;
    goto out;
  b:
    r = 20;
  }
out:
  return r;
}
int main(void) { printf("%d %d\n", pick(0), pick(1)); }
