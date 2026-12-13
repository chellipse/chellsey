/* Extra tokens after #else/#endif inside a skipped #if 0 group are ignored
   by ISO C (6.10.1p7) and gcc -std=c23 -pedantic-errors. */
#if 0
#if 1
#else junk
#endif junk
#endif
int main(void) { return 0; }
