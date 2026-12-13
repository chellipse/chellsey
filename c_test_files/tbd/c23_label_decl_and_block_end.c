/* C23 (6.8.1): labels (`ident:`, `case`, `default`) may precede a declaration
   or appear at the end of a compound statement right before `}`. */
int main(void) {
    int r = 0;
    goto L;
L:
    int x = 5;
    r = x;
    switch (2) {
    case 1:
        r = 99;
        break;
    case 2:
    }
    return r - 5;
}
