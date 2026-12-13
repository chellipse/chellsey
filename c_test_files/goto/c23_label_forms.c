int main(void) {
    int r = 0;
    { goto end; end: }
    switch (1) { case 1: int x = 4; r = x; default: }
    switch (2) { case 1: case 2: default: }
    if (r == 4) label: r += 1;
    return r - 5;
}
