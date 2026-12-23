// error: arithmetic on pointer to an empty aggregate
struct Empty {};
long f(struct Empty *a, struct Empty *b) { return a - b; }
// ---
// error: arithmetic on pointer to an empty aggregate
long f(int (*a)[0], int (*b)[0]) { return a - b; }
