/* Volatile-qualified int: assignment and update are permitted. */
int main(void) { volatile int x = 1; x = 2; return x; }
