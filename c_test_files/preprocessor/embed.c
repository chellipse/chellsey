int main(void) {
    int x =
#embed "byte.bin" limit(1) prefix(1 +) suffix(+ 2)
    ;
    int y =
#embed "byte.bin" __limit__(0) if_empty(7)
    ;
    return x + y;
}
