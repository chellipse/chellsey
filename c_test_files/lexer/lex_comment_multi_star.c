/* dfa_comment bounces EMLC back to MLC on `*`, so comments ending in an even
   number of stars before `/` fail to close and swallow following code.
   gcc returns 2; chellsey returns 1. */
int main(void) {
    int x = 1;
    /* a **/ x = 2; /* b */
    return x;
}
