// std: gnu17
// GNU range designators `[lo ... hi] = v`: the initializer is evaluated
// once and applied to every element in the range; later items override
// earlier ones and vice versa (gcc semantics).

struct P {
    int x, y;
};

int b[4] = {[0 ... 3] = 1, [2] = 5};
int c[4] = {[2] = 5, [0 ... 3] = 1};
int d[2][3] = {[0 ... 1][2] = 9};
struct P ps[3] = {[0 ... 2] = {4, 5}};
int unsized[] = {[1 ... 2] = 7};

int main(void) {
    int n = 0;
    int a[5] = {[1 ... 3] = ++n};
    if (n != 1) return 1;
    if (a[0] != 0 || a[1] != 1 || a[2] != 1 || a[3] != 1 || a[4] != 0) return 2;

    int e[5] = {[1 ... 2] = 8, 9, 10};
    if (e[0] != 0 || e[1] != 8 || e[2] != 8 || e[3] != 9 || e[4] != 10) return 3;

    if (b[0] != 1 || b[1] != 1 || b[2] != 5 || b[3] != 1) return 4;
    if (c[0] != 1 || c[1] != 1 || c[2] != 1 || c[3] != 1) return 5;
    if (d[0][2] != 9 || d[1][2] != 9 || d[0][1] != 0) return 6;
    if (ps[0].x != 4 || ps[2].y != 5) return 7;
    if (sizeof unsized != 3 * sizeof(int) || unsized[0] != 0 || unsized[2] != 7) return 8;

    int m = 0;
    struct P qs[3] = {[0 ... 1] = {++m}, 5};
    if (m != 1 || qs[0].x != 1 || qs[0].y != 0 || qs[1].x != 1 || qs[1].y != 0 || qs[2].x != 5) return 9;
    return 0;
}
