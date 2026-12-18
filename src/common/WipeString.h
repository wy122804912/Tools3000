#pragma once

#include <cstddef>
#include <string>

namespace tools3000::common {

template<typename Char>
struct WipeString {
    std::basic_string<Char>& data;
    ~WipeString() {
        volatile Char* p = data.data();
        for (std::size_t i = 0; i < data.size(); ++i) p[i] = 0;
    }
};

}  // namespace tools3000::common
