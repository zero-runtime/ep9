#include "common.h"
#define WIDTH 480
#define HEIGHT 360
#define DEPTH 3

// A vector is a value here, not an object on the heap: what a good compiler gets by escape analysis.
typedef struct {
  double x, y, z;
} Vec;
static inline Vec add(Vec a, Vec b) { return (Vec){a.x + b.x, a.y + b.y, a.z + b.z}; }
static inline Vec sub(Vec a, Vec b) { return (Vec){a.x - b.x, a.y - b.y, a.z - b.z}; }
static inline Vec scale(Vec a, double k) { return (Vec){a.x * k, a.y * k, a.z * k}; }
static inline double dot(Vec a, Vec b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
static inline Vec unit(Vec a) { return scale(a, 1 / sqrt(dot(a, a))); }

typedef struct {
  Vec from, dir;
} Ray;

typedef struct Shape Shape;
typedef struct {
  double (*hit)(const Shape *, Ray);
  Vec (*normal)(const Shape *, Vec);
  Vec (*color_at)(const Shape *, Vec);
} Methods;
struct Shape {
  const Methods *methods;
  Vec color;
  double shine;
  Vec center;     // sphere
  double radius;  // sphere
  double height;  // floor
};

static double sphere_hit(const Shape *s, Ray ray) {
  Vec oc = sub(ray.from, s->center);
  double b = dot(oc, ray.dir);
  double c = dot(oc, oc) - s->radius * s->radius;
  double d = b * b - c;
  if (d < 0) return -1;
  double q = sqrt(d);
  if (-b - q > 0.0001) return -b - q;
  if (-b + q > 0.0001) return -b + q;
  return -1;
}
static Vec sphere_normal(const Shape *s, Vec p) { return scale(sub(p, s->center), 1 / s->radius); }
static Vec plain_color(const Shape *s, Vec p) {
  (void)p;
  return s->color;
}
static double floor_hit(const Shape *s, Ray ray) {
  if (ray.dir.y > -0.0001 && ray.dir.y < 0.0001) return -1;
  double t = (s->height - ray.from.y) / ray.dir.y;
  return t > 0.0001 ? t : -1;
}
static Vec floor_normal(const Shape *s, Vec p) {
  (void)s;
  (void)p;
  return (Vec){0, 1, 0};
}
static Vec floor_color(const Shape *s, Vec p) {
  bool odd = fmod(floor(p.x) + floor(p.z), 2) != 0;
  return odd ? s->color : scale(s->color, 0.5);
}
static const Methods SPHERE = {sphere_hit, sphere_normal, plain_color};
static const Methods FLOOR = {floor_hit, floor_normal, floor_color};

typedef struct {
  Shape **shapes;
  int count;
  Vec light;
} Scene;

static bool in_shadow(const Scene *s, Ray ray) {
  for (int i = 0; i < s->count; i++)
    if (s->shapes[i]->methods->hit(s->shapes[i], ray) > 0) return true;
  return false;
}

static Vec trace(const Scene *s, Ray ray, int depth) {
  double best = -1;
  const Shape *found = NULL;
  for (int i = 0; i < s->count; i++) {
    const Shape *shape = s->shapes[i];
    double t = shape->methods->hit(shape, ray);
    if (t > 0 && (!found || t < best)) {
      best = t;
      found = shape;
    }
  }
  if (!found) {
    double k = 0.5 * (ray.dir.y + 1);
    return (Vec){1 - k * 0.5, 1 - k * 0.3, 1};
  }
  Vec p = add(ray.from, scale(ray.dir, best));
  Vec n = found->methods->normal(found, p);
  Vec to_light = unit(sub(s->light, p));
  double bright = 0.1;
  if (!in_shadow(s, (Ray){p, to_light})) {
    double d = dot(n, to_light);
    if (d > 0) bright += 0.9 * d;
  }
  Vec color = scale(found->methods->color_at(found, p), bright);
  if (found->shine > 0 && depth > 1) {
    Vec mirror = sub(ray.dir, scale(n, 2 * dot(ray.dir, n)));
    Vec seen = trace(s, (Ray){p, mirror}, depth - 1);
    color = add(scale(color, 1 - found->shine), scale(seen, found->shine));
  }
  return color;
}

static Shape *shape(const Methods *m, Vec color, double shine, Vec center, double radius, double height) {
  Shape *s = must(malloc(sizeof(Shape)));
  *s = (Shape){m, color, shine, center, radius, height};
  return s;
}

static double render(double move) {
  Shape *shapes[5] = {
      shape(&FLOOR, (Vec){0.9, 0.9, 0.8}, 0.1, (Vec){0, 0, 0}, 0, -1),
      shape(&SPHERE, (Vec){0.9, 0.2, 0.2}, 0.3, (Vec){move, 0, -4}, 1, 0),
      shape(&SPHERE, (Vec){0.2, 0.9, 0.2}, 0.5, (Vec){-2.2, 0.2, -5}, 1.2, 0),
      shape(&SPHERE, (Vec){0.2, 0.3, 0.9}, 0, (Vec){2, -0.3, -3.5}, 0.7, 0),
      shape(&SPHERE, (Vec){0.8, 0.8, 0.2}, 0.2, (Vec){0.5, 1.8, -6}, 0.9, 0),
  };
  Scene scene = {shapes, 4 + opaque_one(), {5, 8, 2}};
  Vec eye = {0, 0.5, 1};
  double sum = 0;
  for (int y = 0; y < HEIGHT; y++)
    for (int x = 0; x < WIDTH; x++) {
      Vec dir = unit((Vec){(double)(x * 2 - WIDTH) / HEIGHT, (double)(HEIGHT - y * 2) / HEIGHT, -2});
      Vec c = trace(&scene, (Ray){eye, dir}, DEPTH);
      sum += c.x + c.y * 2 + c.z * 3;
    }
  for (int i = 0; i < 5; i++) free(shapes[i]);
  return sum;
}

int main(void) {
  for (int round = 0; round < ROUNDS; round++) {
    double start = now_ms();
    double result = 0;
    for (int frame = 0; frame < 3; frame++) result += render(round * 0.1 + frame * 0.05);
    double end = now_ms();
    print_time(round, end - start);
    RESULT(round, result);
  }
}
