static int optional_call(void) __attribute__((weakref("missing_call")));
static int optional_data __attribute__((weakref, alias("missing_data")));

int live_data = 3;
static int live_alias __attribute__((weakref("live_data")));

int main(void) {
    if (optional_call)
        return optional_call();
    if (&optional_data)
        return optional_data;
    return live_alias - 3;
}
