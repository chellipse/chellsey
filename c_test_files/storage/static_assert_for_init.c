/* `_Static_assert` as a `for` init clause (N3220 6.7.12, 6.8.5.3): it is
   checked and emits no code, so the loop itself is unaffected. */
int main(void) {
    int s = 0;
    for (static_assert(1); s < 3; s++) {
    }
    for (_Static_assert(sizeof(int) == 4, "int size"); s < 5; s++) {
        s += 10;
    }
    return s; /* 14 */
}
