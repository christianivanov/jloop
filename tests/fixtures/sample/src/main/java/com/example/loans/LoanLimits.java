package com.example.loans;

/** Limits every loan must respect. javac copies these constants into the classes that use them. */
public final class LoanLimits {
    public static final int MAX_MONTHS = 480;

    private LoanLimits() {
    }
}
