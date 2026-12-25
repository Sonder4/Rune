package art.rune.cards;
final class FrameBudget {
  private int tier, slow, fast;
  float scale(boolean still, float interval) {
    if (still || interval >= .099f) {
      fast = slow = 0;
    } else if (interval > .027f) {
      fast = 0;
      if (++slow >= 12) {
        tier = Math.min(2, tier + 1);
        slow = 0;
      }
    } else if (interval < .020f) {
      slow = 0;
      if (++fast >= 120) {
        tier = Math.max(0, tier - 1);
        fast = 0;
      }
    } else {
      fast = slow = 0;
    }
    return still || tier == 0 ? 1f : tier == 1 ? .85f : .70f;
  }
}
