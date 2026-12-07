package com.example.greetings;

import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;

/** A plain unit test: no Spring. */
class TextUtilsTest {

    @Test
    void capitalizesTheFirstLetter() {
        assertEquals("Ada", TextUtils.capitalize("ada"));
    }
}
