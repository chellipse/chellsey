// error: unterminated
/* Prescanning an argument must diagnose an unterminated function-like macro
   invocation rather than matching a `)` outside the argument (N3220 6.10.5p10,
   6.10.5.1p1). gcc rejects `ID(OPEN 41))`; chellsey accepts it and returns 42. */
#define F(x) ((x) + 1)
#define OPEN F(
#define ID(x) x
int main(void) {
    return ID(OPEN 41));
}
