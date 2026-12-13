/* Control may reach the closing `}` of a non-void function: that is valid C,
   only using the missing value is undefined (C17 6.9.1p12). Every call here
   whose callee can fall off discards the result or takes a path that returns. */

void exit(int status);

int empty(void) {
}

int bump_only(int *c, int n) {
    *c += n;
}

int sign_if_positive(int *c, int x) {
    if (x > 0)
        return 1;
    *c += 100;
}

int *pick(int *c, int sel, int *a) {
    switch (sel) {
        case 0:
            return a;
        case 1:
            *c += 1000;
            break;
    }
}

long through_switch(int *c, int sel) {
    switch (sel) {
        case 1:
            return 10;
        case 2:
            *c += 7;
    }
}

int spin_then_exit(int *c, int n) {
    for (;;) {
        if (n-- == 0)
            exit(*c == 1215 ? 0 : 1);
    }
}

int main(void) {
    int counter = 0;
    int x = 5;

    empty();
    (void)empty();
    bump_only(&counter, 3);
    (void)bump_only(&counter, 4);
    if (counter != 7) return 1;

    if (sign_if_positive(&counter, 9) != 1) return 2;
    sign_if_positive(&counter, -9);
    if (counter != 107) return 3;

    if (pick(&counter, 0, &x) != &x) return 4;
    pick(&counter, 1, &x);
    if (counter != 1107) return 5;

    if (through_switch(&counter, 1) != 10) return 6;
    through_switch(&counter, 2);
    through_switch(&counter, 3);
    if (counter != 1114) return 7;

    counter += 101;
    spin_then_exit(&counter, 1000);
    return 8;
}
