//! Scatter2D `Solid` triangulation against silx's (`_cachedTrianglesIndices`
//! of a SOLID `Scatter2D`, Delaunay via scipy/Qhull). Triangles are compared
//! as sorted vertex-index sets. Cocircular ties (a regular grid) are
//! arbitrary in both implementations and are not compared.

use rsplot::delaunay;

fn triangles(x: &[f64], y: &[f64]) -> Vec<[usize; 3]> {
    let mut t: Vec<[usize; 3]> = delaunay(x, y)
        .triangles
        .iter()
        .map(|&[a, b, c]| {
            let mut v = [a, b, c];
            v.sort_unstable();
            v
        })
        .collect();
    t.sort_unstable();
    t
}

#[test]
fn delaunay_matches_silx_on_a_quad_with_centre() {
    let (x, y) = ([0.0, 4.0, 0.0, 4.0, 2.0], [0.0, 0.0, 3.0, 3.0, 1.5]);
    assert_eq!(
        triangles(&x, &y),
        [[0, 1, 4], [0, 2, 4], [1, 3, 4], [2, 3, 4]]
    );
}

#[test]
fn delaunay_matches_silx_on_scattered_points() {
    let x = [
        0.856, 2.368, 8.013, 5.822, 0.941, 4.331, 4.791, 1.597, 7.346, 1.137, 3.912, 5.167,
    ];
    let y = [
        3.014, 4.108, 5.165, 6.694, 1.989, 4.54, 4.874, 2.049, 0.01, 6.814, 2.089, 2.198,
    ];
    assert_eq!(
        triangles(&x, &y),
        [
            [0, 1, 7],
            [0, 1, 9],
            [0, 4, 7],
            [1, 5, 9],
            [1, 5, 10],
            [1, 7, 10],
            [2, 3, 6],
            [2, 6, 11],
            [2, 8, 11],
            [3, 6, 9],
            [4, 7, 8],
            [5, 6, 9],
            [5, 6, 11],
            [5, 10, 11],
            [7, 8, 10],
            [8, 10, 11]
        ]
    );
}
