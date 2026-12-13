/* #if ternary `?:` must apply usual arithmetic conversions across its arms.
   gcc returns 3; chellsey returns 0. */
int main(void) {
    int r = 0;
#if (1 ? -1 : 1U) > 0
    r += 1;
#endif
#if (0 ? 1U : -1) > 0
    r += 2;
#endif
    return r;
}
