/* A function designator compared with itself: both operands decay to the
   same pointer to the function (N3220 6.3.2.1p4, 6.5.10). */
int f(void) { return 1; }
int main(void) { return f == f; }
