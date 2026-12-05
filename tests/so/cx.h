// The exception libcxb.so throws and libcxa.so catches. Both objects emit its type information, and the handler matches only if both use one copy.
#pragma once
struct Err {
  int code;
};
