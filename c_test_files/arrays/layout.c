// ME-8 batch 3: array storage layout. Arrays align to their element, except
// that a local array of 16+ bytes gets 16-byte alignment (SysV psABI §3.1.2);
// adjacent objects never overlap. Returns 1.

int main(void) {
    char tag = 1;
    long big[3];
    char small[3];
    int quad[4];
    char after = 2;

    if ((long)big % 16 != 0) return 2;
    if ((long)quad % 16 != 0) return 3;
    if ((long)&small[1] - (long)small != 1) return 4;

    // fill every array completely, then check the scalars beside them
    for (int i = 0; i < 3; i++) {
        big[i] = -1;
        small[i] = -1;
    }
    for (int i = 0; i < 4; i++)
        quad[i] = -1;
    if (tag != 1 || after != 2) return 5;

    // the last element of each array is intact after its neighbours' writes
    if (big[2] != -1 || small[2] != -1 || quad[3] != -1) return 6;

    return tag;
}
