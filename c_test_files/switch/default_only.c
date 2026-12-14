/* A switch with only a default, and switches with no cases at all: the
   controlling expression is still evaluated for its side effects. */
static int calls;

static int side(int x) {
    calls += 1;
    return x;
}

static int only_default(int x) {
    int r = 0;
    switch (x) {
        default:
            r = 7;
            break;
    }
    return r;
}

static int no_cases(int x) {
    int r = 3;
    switch (side(x)) {
    }
    return r;
}

static int no_cases_no_braces_body(int x) {
    switch (side(x)) {
        /* empty body */
    }
    return x + 1;
}

int main(void) {
    int fails = 0;
    if (only_default(0) != 7) fails += 1;
    if (only_default(-5) != 7) fails += 1;
    calls = 0;
    if (no_cases(42) != 3) fails += 1;
    if (calls != 1) fails += 1;
    if (no_cases_no_braces_body(10) != 11) fails += 1;
    if (calls != 2) fails += 1;
    return fails;
}
