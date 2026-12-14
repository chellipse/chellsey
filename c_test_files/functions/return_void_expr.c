void add_to(int *p, int n) {
    *p += n;
}

void tail_call(int *p, int n) {
    return add_to(p, n);
}

void return_cast(int *p) {
    return (void)(*p += 10);
}

void return_cond(int *p, int choose) {
    return choose ? add_to(p, 3) : add_to(p, 7);
}

void return_comma(int *p) {
    return (*p += 1, add_to(p, 2));
}

void *bump_and_ptr(int *p) {
    *p += 5;
    return p;
}

void return_deref_void_ptr(int *p) {
    return *(bump_and_ptr(p));
}

void early_return(int *p, int stop) {
    if (stop)
        return add_to(p, 100);
    *p += 1000;
}

int main(void) {
    int x = 0;
    tail_call(&x, 4);        // 4
    return_cast(&x);         // 14
    return_cond(&x, 1);      // 17
    return_cond(&x, 0);      // 24
    return_comma(&x);        // 27
    return_deref_void_ptr(&x); // 32
    early_return(&x, 1);     // 132
    early_return(&x, 0);     // 1132
    return x == 1132 ? 0 : 1;
}
