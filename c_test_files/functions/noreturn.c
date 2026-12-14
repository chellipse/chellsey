void exit(int status);

_Noreturn void die_now(int status) { exit(status); }

_Noreturn void die_if(int *p, int want) {
    *p += 1;
    exit(*p == want ? 0 : 1);
}

int main(void) {
    int x = 0;
    if (x != 0)
        die_now(1);
    die_if(&x, 1);
    return 1;
}
