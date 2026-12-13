int main(void) {
    int r = 0;
#if (1 ? -1 : (1U + 1)) > 0
    r += 1;
#endif
#if (1 ? -1 : (1U / 0)) > 0
    r += 2;
#endif
#if (1 ? -1 : (1U << 1)) > 0
    r += 4;
#endif
#if (1 ? -1 : (1U < 2)) < 0
    r += 8;
#endif
    return r;
}
