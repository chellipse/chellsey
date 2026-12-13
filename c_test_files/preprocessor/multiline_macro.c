#define ADD(a, b) ((a) + (b))
#define NEST(x) ADD(x, 1)

// line comment with splice \
int skipped_by_comment = 1000;

in\
t main(void) {
    int a = ADD(10,
                20);
    int b = ADD
        (3,
         4);
    int c = NEST(
        (5 + 6)
    );
    int d = 1\
2;
    return a + b + c + d;
}
