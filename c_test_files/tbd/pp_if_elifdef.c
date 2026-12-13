/* C23 #elifdef / #elifndef are silently skipped inside #if 0 (and panic in
   active branches). gcc returns 42; chellsey returns 2. */
#define X
int main(void) {
#if 0
    return 1;
#elifdef X
    return 42;
#else
    return 2;
#endif
}
