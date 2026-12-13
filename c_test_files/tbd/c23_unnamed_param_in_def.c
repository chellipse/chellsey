/* C23 (6.9.1p6): function definitions may omit names of unused parameters. */
int f(int, int x) {
    return x;
}

int main(void) {
    return f(1, 0);
}
