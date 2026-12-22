#include <iostream>
#include <stdexcept>

thread_local volatile int value = 39;

struct Guard {
    ~Guard() { ++value; }
};

int main() {
    try {
        Guard guard;
        value += 2;
        throw std::runtime_error("caught");
    } catch (const std::exception &e) {
        std::cout << e.what() << " tls=" << value << '\n';
    }
    return value != 42;
}
