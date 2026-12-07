package com.example.loans;

import java.math.BigDecimal;
import java.math.RoundingMode;
import lombok.Value;

/** An amount of money, always with two decimals. */
@Value
public class Money {
    BigDecimal amount;

    public static Money of(String amount) {
        return of(new BigDecimal(amount));
    }

    public static Money of(BigDecimal amount) {
        return new Money(amount.setScale(2, RoundingMode.HALF_EVEN));
    }

    public Money plus(Money other) {
        return of(amount.add(other.amount));
    }

    public Money minus(Money other) {
        return of(amount.subtract(other.amount));
    }

    public Money times(int factor) {
        return of(amount.multiply(BigDecimal.valueOf(factor)));
    }

    @Override
    public String toString() {
        return amount.toPlainString();
    }
}
