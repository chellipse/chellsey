// std: gnu17
// GNU `extern void v;`: a declaration naming an object of incomplete
// type, usable at least for its address type and `sizeof` (as `void`).

extern void v;

// a discarded read of the void object is accepted (as gcc)
static void discarded(void) { v; }

int main(void) {
    discarded();
    if (sizeof v != 1) return 1;
    if (sizeof(void) != 1) return 2;
    return 0;
}
