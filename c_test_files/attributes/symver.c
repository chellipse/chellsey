int old_api(void) __attribute__((symver("api@V1")));
int old_api(void) {
    return 1;
}

int new_api(void) __attribute__((symver("api@@V2")));
int new_api(void) {
    return 2;
}

int versioned_data __attribute__((symver("data@V1"))) = 3;

int main(void) {
    return old_api() + new_api() - versioned_data;
}
