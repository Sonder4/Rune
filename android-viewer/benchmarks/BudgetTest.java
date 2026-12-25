package art.rune.cards;
public class BudgetTest {
  public static void main(String[] args) {
    FrameBudget budget = new FrameBudget();
    float result = 1;
    for (int i = 0; i < 24; i++) result = budget.scale(false, .032f);
    if (result != .70f || budget.scale(true, .032f) != 1f)
      throw new AssertionError();
    for (int i = 0; i < 240; i++) result = budget.scale(false, .016f);
    if (result != 1f)
      throw new AssertionError();
    System.out.println("PASS: sustained load, native still frame, recovery");
  }
}
